// SPDX-License-Identifier: CC0-1.0

//! What a pre-token-generation function's answer changes about the tokens that generation
//! mints.
//!
//! A trigger of this service can "modify the outcome of the operations that invoked them"
//! (`LambdaConfigType`, this service's model), and the outcome a pre-token-generation
//! trigger precedes is the token triple itself: the function answers with the claims, the
//! scopes and the group configuration the tokens are to carry, and Amazon Cognito mints them
//! with exactly that. So the answer is not decoration the minting may ignore — it is an
//! input to it, which is what this module turns the answered event into
//! ([`TokenOverrides::read`]) and what [`crate::state`]'s token minting applies.
//!
//! The answer carries the overrides under the member of the trigger CONTRACT the pool
//! CONFIGURED, and that member states which tokens it customises:
//!
//! * `response.claimsOverrideDetails`, the first contract, customises the identity token's
//!   own claims: `claimsToAddOrOverride` and `claimsToSuppress` reach that token alone, with
//!   `groupOverrideDetails` beside them.
//! * `response.claimsAndScopeOverrideDetails`, the second, customises each token's claims
//!   separately and the access token's scopes: `idTokenGeneration` and
//!   `accessTokenGeneration`, each with their own `claimsToAddOrOverride` and
//!   `claimsToSuppress`, the access token's `scopesToAdd` and `scopesToSuppress`, and the
//!   same `groupOverrideDetails` beside them.
//!
//! WHICH of the two is read is the pool's configuration and not the answer's choice
//! ([`TriggerContract`]): `PreTokenGenerationVersionConfigType.LambdaVersion` is "the user
//! pool trigger version of the request that Amazon Cognito sends to your Lambda function.
//! Higher-numbered versions add fields that support new features" (this service's model), so
//! a function invoked under the first version answers the first contract and the members the
//! second one added are not part of the event it was handed — they customise nothing. The
//! first contract's claim values are TEXT, so a value answered as a number or a boolean is
//! carried as the text of it, which is the only form that contract's claim map has.
//!
//! `groupOverrideDetails` is the member BOTH contracts share, and it is not one token's: the
//! group configuration is the user's membership, so the replacement reaches the
//! `cognito:groups` claim of both tokens, exactly as a stored membership does
//! (`AdminAddUserToGroup`: the claim is "to their access and identity tokens"), while the
//! `cognito:roles` and `cognito:preferred_role` claims it also replaces exist in the identity
//! token alone.
//!
//! Four rules the whole contract follows, whichever member carried it:
//!
//! * the claims that identify a token, its subject, its lifetime and its scopes are
//!   RESERVED ([`RESERVED_CLAIMS`]): a function cannot override or suppress one, so a
//!   token's identity is never the function's to rewrite;
//! * `claimsToSuppress` takes every OTHER claim it names out of its token entirely — a
//!   claim the user's profile contributed and one this service generated from the pool's
//!   own state alike, the group claims included ([`is_group_configuration_claim`]), since a
//!   function suppresses a claim precisely to keep it out of a token it does not trust
//!   with it; and a claim COMPUTED FROM a suppressed one goes with it
//!   ([`MEMBERSHIP_DERIVED_CLAIMS`]), so a token stating none of the user's groups states
//!   nothing those groups grant either;
//! * a claim named in both `claimsToAddOrOverride` and `claimsToSuppress` is ADDED, so a
//!   suppression that the same answer also gives a value for is ignored — and a group
//!   claim, whose value is [`GROUP_OVERRIDE_DETAILS`]'s to state and not
//!   `claimsToAddOrOverride`'s, is therefore suppressed even by an answer that also lists
//!   it there;
//! * `groupOverrideDetails` REPLACES the group configuration the event reported: the
//!   groups, the roles and the preferred role become the ones it names, a member it does
//!   not name is suppressed, and an answer carrying no such object at all — one that leaves
//!   the member out, and one that states it as nothing at all — leaves the stored
//!   configuration standing.
//!
//! An answer whose members are not in the form their contract defines is no answer to read:
//! the sign-in is refused rather than served with whatever could be salvaged
//! ([`answer_is_unreadable`]).
//!
//! An answer is a function's OUTPUT, so every list and map it carries is caller-driven. Each
//! of them is therefore BOUNDED where it is read ([`MAX_OVERRIDE_ENTRIES`],
//! [`MAX_OVERRIDE_TEXT_BYTES`], [`MAX_CLAIM_VALUE_BYTES`]), which is before the minting
//! takes this service's state lock: what one answer can cost every other request of this
//! service is a constant, whatever the function returned.

use std::collections::HashSet;

use ::serde_json::{Map, Value};

use crate::state::GroupRoleClaims;

/// The half of an answered event the overrides live in: the response the function filled in.
const RESPONSE: &str = "response";

/// The first trigger contract's member, which customises the identity token.
const CLAIMS_OVERRIDE_DETAILS: &str = "claimsOverrideDetails";

/// The second trigger contract's member, which customises both tokens and the access
/// token's scopes.
const CLAIMS_AND_SCOPE_OVERRIDE_DETAILS: &str = "claimsAndScopeOverrideDetails";

/// The second contract's member for what the IDENTITY token carries.
const ID_TOKEN_GENERATION: &str = "idTokenGeneration";

/// The second contract's member for what the ACCESS token carries.
const ACCESS_TOKEN_GENERATION: &str = "accessTokenGeneration";

/// The claims a function gives values for.
const CLAIMS_TO_ADD_OR_OVERRIDE: &str = "claimsToAddOrOverride";

/// The claims a function takes out of the token.
const CLAIMS_TO_SUPPRESS: &str = "claimsToSuppress";

/// The scopes a function adds to the access token's own.
const SCOPES_TO_ADD: &str = "scopesToAdd";

/// The scopes a function takes out of the access token's.
const SCOPES_TO_SUPPRESS: &str = "scopesToSuppress";

/// The group configuration a function replaces the user's with.
const GROUP_OVERRIDE_DETAILS: &str = "groupOverrideDetails";

/// The group names that replace the user's memberships in the tokens' `cognito:groups`.
const GROUPS_TO_OVERRIDE: &str = "groupsToOverride";

/// The role ARNs that replace the identity token's `cognito:roles`.
const IAM_ROLES_TO_OVERRIDE: &str = "iamRolesToOverride";

/// The role that replaces the identity token's `cognito:preferred_role`.
const PREFERRED_ROLE: &str = "preferredRole";

/// The namespace Amazon Cognito keeps for the claims IT writes into a token: a function
/// may give no claim under it a value, so a `cognito:`-prefixed claim a token carries is one
/// this service computed from the pool's own state and never one an answer invented
/// ([`is_overridable`]).
///
/// The claims of this namespace a token carries are the user's own membership
/// ([`is_group_configuration_claim`]) and the name the pool holds it under
/// (`cognito:username`), each of which a relying party trusts as a statement of the pool's.
const COGNITO_CLAIM_PREFIX: &str = "cognito:";

/// The claims a pre-token-generation function may NEITHER give a value for NOR suppress, so
/// an answer naming one leaves the claim the minting computed standing. Two kinds, marked
/// below:
///
/// * the claims Amazon Cognito reserves for itself, which state a token's issuer, audience,
///   subject, lifetime and use, and which a verifier reads to tell one token of a sign-in
///   from another;
/// * `scope`, whose own members of the contract state what the access token is authorized
///   for — [`SCOPES_TO_ADD`] and [`SCOPES_TO_SUPPRESS`]
///   ([`TokenOverrides::access_scopes`]) — so the claim that renders them is not a claim
///   member's to write or to remove.
const RESERVED_CLAIMS: &[&str] = &[
    // Reserved by the service.
    "acr",
    "amr",
    "at_hash",
    "aud",
    "auth_time",
    "azp",
    "client_id",
    "cognito:username",
    "exp",
    "iat",
    "identities",
    "iss",
    "jti",
    "nbf",
    "nonce",
    "origin_jti",
    "sub",
    "token_use",
    "username",
    // Owned by the answer's own scope members.
    "scope",
];

/// The claim that states the user's group MEMBERSHIP: "a user who is in a group … populates
/// a `cognito:groups` claim to their access and identity tokens" (`AdminAddUserToGroup` in
/// this service's model).
const GROUPS_CLAIM: &str = "cognito:groups";

/// The claims a pool computes FROM that membership: "Amazon Cognito ID tokens have a
/// `cognito:preferred_role` claim that presents the highest-precedence group that a user
/// belongs to. Both ID and access tokens also contain a `cognito:groups` claim"
/// (`CreateGroup$RoleArn` in this service's model), so each of these states what the groups
/// in that claim grant and neither says anything on its own.
///
/// A suppression of the membership claim therefore reaches them too
/// ([`ClaimOverrides::read`]): a token that does not state which groups the user is in does
/// not state what those groups grant either.
const MEMBERSHIP_DERIVED_CLAIMS: &[&str] = &["cognito:preferred_role", "cognito:roles"];

/// Whether `claim` is one whose VALUE [`GROUP_OVERRIDE_DETAILS`] states
/// ([`TokenOverrides::group_claims`]): the group configuration is answered through that
/// member, so a value `claimsToAddOrOverride` gives one of them is not read. The membership
/// claim and the claims computed from it, named once each ([`GROUPS_CLAIM`],
/// [`MEMBERSHIP_DERIVED_CLAIMS`]) so the two readings cannot drift apart.
///
/// Their presence is a different question from their value: a claim this service generated
/// from the pool's own state is still a claim of the token, so an answer that names one for
/// SUPPRESSION takes it out of that token like any other.
fn is_group_configuration_claim(claim: &str) -> bool {
    claim == GROUPS_CLAIM || MEMBERSHIP_DERIVED_CLAIMS.contains(&claim)
}

/// Whether a function may give `claim` a value: every claim but the reserved ones
/// ([`RESERVED_CLAIMS`]), the ones another member states the value of
/// ([`is_group_configuration_claim`]) and every other claim of the namespace this service
/// writes its own statements in ([`COGNITO_CLAIM_PREFIX`]) — a claim of that namespace is
/// the pool's own statement about the user, so no answer invents one.
fn is_overridable(claim: &str) -> bool {
    !RESERVED_CLAIMS.contains(&claim)
        && !is_group_configuration_claim(claim)
        && !claim.starts_with(COGNITO_CLAIM_PREFIX)
}

/// Whether a function may take `claim` out of its token: every claim but the reserved ones
/// ([`RESERVED_CLAIMS`]).
fn is_suppressible(claim: &str) -> bool {
    !RESERVED_CLAIMS.contains(&claim)
}

/// The most entries this service reads from ONE member of an answer — a claim map, a claim
/// name list, a scope list, a group list or a role list. Entries past it are not read.
///
/// A bound rather than a modelled limit: the member is a function's own output, and what the
/// minting does with it runs under this service's state lock, so the number of entries one
/// answer can put through that work is capped here instead of being whatever the function
/// returned.
const MAX_OVERRIDE_ENTRIES: usize = 50;

/// The longest text this service reads as one entry of an answer: a claim name, a group
/// name, a role ARN or a scope. The longest of those the model bounds is an ARN, "min 20,
/// max 2048" (`smithy_query(query="shape",shape="ArnType")`), against `GroupNameType`'s 128
/// and `ScopeType`'s 256 — so a longer entry names none of them and is not read.
const MAX_OVERRIDE_TEXT_BYTES: usize = 2048;

/// The largest claim VALUE this service reads from an answer, as the JSON the function
/// stated it as. A claim is one statement about the user, and a token is a bearer credential
/// a client carries in a header, so a larger value is not read.
const MAX_CLAIM_VALUE_BYTES: usize = 4096;

/// The longest a SCOPE is: `ScopeType` is "length min 1, max 256"
/// (`smithy_query(query="shape",shape="ScopeType")`).
const MAX_SCOPE_BYTES: usize = 256;

/// Whether `stated` is a scope at all: `ScopeType`'s own form, which is
/// `^[\x21\x23-\x5B\x5D-\x7E]+$` of length 1 to [`MAX_SCOPE_BYTES`]
/// (`smithy_query(query="shape",shape="ScopeType")`) — every printable ASCII character but
/// the space that SEPARATES two scopes in the claim that renders them ("a list of
/// space-delimited, case-sensitive strings", RFC 6749 §3.3), the double quote and the
/// backslash.
///
/// A value outside that form names no scope, so it reaches the access token's `scope` claim
/// neither whole nor split into the parts it looks like: the claim would otherwise state
/// scopes nobody authorized.
fn is_scope(stated: &str) -> bool {
    !stated.is_empty()
        && stated.len() <= MAX_SCOPE_BYTES
        && stated
            .bytes()
            .all(|byte| matches!(byte, 0x21 | 0x23..=0x5B | 0x5D..=0x7E))
}

/// How many bytes a claim value takes as the JSON the function answered it as.
fn claim_value_bytes(value: &Value) -> usize {
    match value {
        Value::String(text) => text.len(),
        stated => stated.to_string().len(),
    }
}

/// Which trigger CONTRACT a pre-token-generation function answers under: the one the pool's
/// configured trigger version asks for.
///
/// `PreTokenGenerationVersionConfigType.LambdaVersion` names the version of the event the
/// function is handed, and "higher-numbered versions add fields that support new features"
/// (this service's model) — so the members a later version added are not part of an earlier
/// version's event, and an answer that fills them in under that earlier version customises
/// nothing. The pool's configuration decides this, never the answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TriggerContract {
    /// The FIRST contract, which [`super::PRE_TOKEN_GENERATION_V1`] asks for: the identity
    /// token's claims under [`CLAIMS_OVERRIDE_DETAILS`], whose claim values are text.
    First,
    /// The SECOND contract, which every higher version asks for: both tokens' claims and the
    /// access token's scopes under [`CLAIMS_AND_SCOPE_OVERRIDE_DETAILS`].
    Second,
}

impl TriggerContract {
    /// The contract the configured trigger version `trigger_version` answers under: the
    /// first for the base version, and the second for every higher one, which is where the
    /// members that customise each token separately arrived.
    #[must_use]
    pub fn of_version(trigger_version: &str) -> Self {
        match trigger_version == super::PRE_TOKEN_GENERATION_V1 {
            true => Self::First,
            false => Self::Second,
        }
    }

    /// The response member this contract carries its overrides in.
    fn member(self) -> &'static str {
        match self {
            Self::First => CLAIMS_OVERRIDE_DETAILS,
            Self::Second => CLAIMS_AND_SCOPE_OVERRIDE_DETAILS,
        }
    }
}

/// The value a claim an answer gave a value for CARRIES, under `contract`, or `None` for a
/// value that contract's claim map has no form for.
///
/// The second contract's claim values are the JSON the function stated, so a claim it
/// answered as a list or an object is carried as one. The first contract's are TEXT — its
/// claim map is a map of string to string — so a number or a boolean is carried as the text
/// of it (`7` becomes `"7"`), and a value with no text form at all states no claim.
fn claim_value(value: &Value, contract: TriggerContract) -> Option<Value> {
    match contract {
        TriggerContract::Second => Some(value.clone()),
        TriggerContract::First => match value {
            Value::String(_) => Some(value.clone()),
            Value::Number(_) | Value::Bool(_) => Some(Value::String(value.to_string())),
            Value::Null | Value::Array(_) | Value::Object(_) => None,
        },
    }
}

/// What a pre-token-generation function's answer changes about one token: the claims it
/// gives values for, and the claims it takes out.
#[derive(Debug, Clone, Default, PartialEq)]
struct ClaimOverrides {
    /// The claims the function gave values for, the names that are not a claim member's to
    /// write dropped ([`is_overridable`]). The value is the JSON the function answered with,
    /// so a claim it stated as a list or a number is carried as one.
    add_or_override: Map<String, Value>,
    /// The claims the function took out, reserved names dropped ([`is_suppressible`]).
    suppress: Vec<String>,
}

impl ClaimOverrides {
    /// What `details` — one contract member's object — changes about its token, read under
    /// the contract `contract` the pool configured.
    fn read(details: Option<&Value>, contract: TriggerContract) -> Self {
        let Some(details) = details else {
            return Self::default();
        };
        let add_or_override = details
            .get(CLAIMS_TO_ADD_OR_OVERRIDE)
            .and_then(Value::as_object)
            .map(|members| {
                members
                    .iter()
                    .filter(|(name, _)| {
                        is_overridable(name) && name.len() <= MAX_OVERRIDE_TEXT_BYTES
                    })
                    .filter(|(_, value)| claim_value_bytes(value) <= MAX_CLAIM_VALUE_BYTES)
                    .filter_map(|(name, value)| {
                        Some((name.clone(), claim_value(value, contract)?))
                    })
                    .take(MAX_OVERRIDE_ENTRIES)
                    .collect()
            })
            .unwrap_or_default();
        let mut suppress: Vec<String> = read_text_list(details.get(CLAIMS_TO_SUPPRESS))
            .into_iter()
            .filter(|name| is_suppressible(name))
            .collect();
        // A claim computed FROM the membership claim goes with it
        // ([`MEMBERSHIP_DERIVED_CLAIMS`]): the roles a token reports are the roles the
        // groups it reports grant, so suppressing the membership suppresses them as well,
        // whether or not the answer named them too.
        if suppress.iter().any(|name| name == GROUPS_CLAIM) {
            for derived in MEMBERSHIP_DERIVED_CLAIMS {
                if !suppress.iter().any(|name| name == derived) {
                    suppress.push((*derived).to_string());
                }
            }
        }
        Self {
            add_or_override,
            suppress,
        }
    }

    /// Apply this answer to the `claims` the minting computed: a suppressed claim is taken
    /// out, and a claim the answer gives a value for carries that value — including one it
    /// also named for suppression, which is the suppression Amazon Cognito ignores.
    fn apply(&self, claims: &mut Value) {
        let Some(members) = claims.as_object_mut() else {
            return;
        };
        for name in &self.suppress {
            members.remove(name);
        }
        for (name, value) in &self.add_or_override {
            members.insert(name.clone(), value.clone());
        }
    }
}

/// The group configuration a function replaced the user's with: what the tokens'
/// `cognito:groups`, and the identity token's `cognito:roles` and `cognito:preferred_role`,
/// carry instead of the user's stored memberships.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct GroupOverride {
    groups: Vec<String>,
    roles: Vec<String>,
    preferred_role: Option<String>,
}

/// What a pre-token-generation function's answer changes about the tokens the generation
/// that invoked it mints — and, for a generation no such function ran for, nothing
/// ([`TokenOverrides::none`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TokenOverrides {
    id_claims: ClaimOverrides,
    access_claims: ClaimOverrides,
    scopes_to_add: Vec<String>,
    scopes_to_suppress: Vec<String>,
    /// The audience the answer asked the ACCESS token to carry, where it asked for one: the
    /// one claim of the reserved set the second contract may state on that token, and only
    /// as the app client's own id ([`TokenOverrides::apply_to_access_token`]).
    access_aud: Option<String>,
    /// The replacement group configuration, and `None` where the answer carried no
    /// `groupOverrideDetails` at all — which asks for no change, so the user's stored
    /// memberships stand.
    group_override: Option<GroupOverride>,
}

/// Whether `answered` carries override details this service cannot read as the contract
/// `contract` defines them — an answer Amazon Cognito "encounters an invalid Lambda
/// response" for (this service's model for `InvalidLambdaResponseException`), so the
/// operation that invoked the function is refused and mints no token.
///
/// Each contract member is an OBJECT of the members that contract defines —
/// `claimsOverrideDetails` with its claim maps, `claimsAndScopeOverrideDetails` with one
/// object per token (this module's header) — and each member INSIDE it has one form too:
/// the claim map is an object, the claim-name, scope, group and role lists are lists of
/// text, the preferred role is one role, and the first contract's claim values are text. A
/// member answered in another form is not that member, so there is no answer to read rather
/// than one to read differently. A member the answer leaves out, and one it states as
/// nothing at all, asks for no change and is not about this question.
#[must_use]
pub fn answer_is_unreadable(answered: &Value, contract: TriggerContract) -> bool {
    let Some(response) = answered.get(RESPONSE) else {
        return false;
    };
    if [CLAIMS_AND_SCOPE_OVERRIDE_DETAILS, CLAIMS_OVERRIDE_DETAILS]
        .iter()
        .filter_map(|member| response.get(member))
        .any(|details| !matches!(details, Value::Object(_) | Value::Null))
    {
        return true;
    }
    // Only the member of the CONFIGURED contract is read, so only its own members have a
    // form to answer in: what a function filled in under the other contract customises
    // nothing and is not judged.
    let Some(details) = response.get(contract.member()).filter(|details| details.is_object())
    else {
        return false;
    };
    if group_override_is_unreadable(details.get(GROUP_OVERRIDE_DETAILS)) {
        return true;
    }
    match contract {
        TriggerContract::First => claims_are_unreadable(Some(details), contract),
        TriggerContract::Second => [ID_TOKEN_GENERATION, ACCESS_TOKEN_GENERATION]
            .iter()
            .any(|member| match details.get(member) {
                Some(Value::Object(_)) | None | Some(Value::Null) => {
                    let generation = details.get(member).filter(|stated| stated.is_object());
                    claims_are_unreadable(generation, contract)
                        || [SCOPES_TO_ADD, SCOPES_TO_SUPPRESS].iter().any(|scopes| {
                            !is_absent_or_text_list(
                                generation.and_then(|generation| generation.get(scopes)),
                            )
                        })
                }
                Some(_) => true,
            }),
    }
}

/// Whether the claim members of `generation` — one contract member's object — are in a form
/// this service cannot read them in ([`answer_is_unreadable`]).
fn claims_are_unreadable(generation: Option<&Value>, contract: TriggerContract) -> bool {
    let Some(generation) = generation else {
        return false;
    };
    let add_or_override = generation.get(CLAIMS_TO_ADD_OR_OVERRIDE);
    if !matches!(add_or_override, Some(Value::Object(_)) | Some(Value::Null) | None) {
        return true;
    }
    // The first contract's claim map is a map of text, so a value with no text form states
    // no claim that contract can carry ([`claim_value`]). Only a claim the answer may
    // actually give a value for is read at all ([`is_overridable`]), so an entry naming a
    // claim no answer writes is dropped by its NAME before its value is a question.
    if let Some(members) = add_or_override.and_then(Value::as_object) {
        if members
            .iter()
            .filter(|(name, _)| is_overridable(name))
            .any(|(_, value)| !value.is_null() && claim_value(value, contract).is_none())
        {
            return true;
        }
    }
    !is_absent_or_text_list(generation.get(CLAIMS_TO_SUPPRESS))
}

/// Whether the `groupOverrideDetails` an answer stated is in a form this service cannot read
/// a group configuration in: a value that is neither an object nor nothing at all, a group or
/// role member that is not a list of text, or a preferred role that is not one role
/// ([`answer_is_unreadable`]).
fn group_override_is_unreadable(stated: Option<&Value>) -> bool {
    let Some(stated) = stated else {
        return false;
    };
    if stated.is_null() {
        return false;
    }
    let Some(members) = stated.as_object() else {
        return true;
    };
    if [GROUPS_TO_OVERRIDE, IAM_ROLES_TO_OVERRIDE]
        .iter()
        .any(|member| !is_absent_or_text_list(members.get(*member)))
    {
        return true;
    }
    !matches!(
        members.get(PREFERRED_ROLE),
        Some(Value::String(_)) | Some(Value::Null) | None
    )
}

/// Whether `stated` is a member a list of text may be read from: a list whose every entry is
/// text, nothing at all, or a member the answer left out.
fn is_absent_or_text_list(stated: Option<&Value>) -> bool {
    match stated {
        None | Some(Value::Null) => true,
        Some(Value::Array(entries)) => entries.iter().all(Value::is_string),
        Some(_) => false,
    }
}

impl TokenOverrides {
    /// What a generation that invoked no function changes: nothing, so every claim, scope
    /// and group claim is the one the stored state computes.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// What the function that answered `answered` asks the tokens to carry, under the
    /// contract `contract` the pool configured.
    ///
    /// The overrides are read from the member of THAT contract alone: the members another
    /// contract defines are not part of the event this function was handed, so an answer
    /// that filled them in customises nothing. An answer that filled in nothing of its own
    /// contract, or that is not a document at all, asks for no change either.
    #[must_use]
    pub fn read(answered: &Value, contract: TriggerContract) -> Self {
        let Some(response) = answered.get(RESPONSE) else {
            return Self::none();
        };
        let Some(details) = response
            .get(contract.member())
            .filter(|details| details.is_object())
        else {
            return Self::none();
        };
        match contract {
            // The first contract customises the identity token's own claims, so the access
            // token of such a generation carries the claims the stored state computed for
            // it — bar the group configuration, which is both tokens' (see this module's
            // header).
            TriggerContract::First => Self {
                id_claims: ClaimOverrides::read(Some(details), contract),
                access_claims: ClaimOverrides::default(),
                scopes_to_add: Vec::new(),
                scopes_to_suppress: Vec::new(),
                access_aud: None,
                group_override: group_override(details),
            },
            TriggerContract::Second => {
                let access = details.get(ACCESS_TOKEN_GENERATION);
                Self {
                    id_claims: ClaimOverrides::read(details.get(ID_TOKEN_GENERATION), contract),
                    access_claims: ClaimOverrides::read(access, contract),
                    scopes_to_add: read_scope_list(
                        access.and_then(|access| access.get(SCOPES_TO_ADD)),
                    ),
                    scopes_to_suppress: read_scope_list(
                        access.and_then(|access| access.get(SCOPES_TO_SUPPRESS)),
                    ),
                    access_aud: access.and_then(requested_access_aud),
                    group_override: group_override(details),
                }
            }
        }
    }

    /// The group configuration the minted tokens carry: the one the function replaced it
    /// with, or `stored` where it asked for no replacement.
    #[must_use]
    pub(crate) fn group_claims(
        &self,
        stored_groups: Vec<String>,
        stored_roles: GroupRoleClaims,
    ) -> (Vec<String>, GroupRoleClaims) {
        match &self.group_override {
            None => (stored_groups, stored_roles),
            Some(replacement) => (
                replacement.groups.clone(),
                GroupRoleClaims {
                    roles: replacement.roles.clone(),
                    preferred_role: replacement.preferred_role.clone(),
                },
            ),
        }
    }

    /// The scopes the minted access token is authorized for: the ones `granted` by the
    /// sign-in, plus the ones the function added, less the ones it suppressed. A scope the
    /// same answer both adds and suppresses is added, as a claim in both members is.
    ///
    /// Every membership question is answered against a SET, so the merge is linear in the
    /// scopes it carries — each list's entry count is bounded by [`MAX_OVERRIDE_ENTRIES`]
    /// already, and this keeps the work linear in them rather than quadratic.
    #[must_use]
    pub(crate) fn access_scopes(&self, granted: Vec<String>) -> Vec<String> {
        let added: HashSet<&str> = self.scopes_to_add.iter().map(String::as_str).collect();
        let suppressed: HashSet<&str> =
            self.scopes_to_suppress.iter().map(String::as_str).collect();
        // The grant's own scopes first, in the order it authorized them, less the ones the
        // answer suppressed without also giving a value for.
        let mut scopes: Vec<String> = granted
            .into_iter()
            .filter(|scope| {
                !suppressed.contains(scope.as_str()) || added.contains(scope.as_str())
            })
            .collect();
        // Then the ones the answer added that the list does not carry yet, in the order it
        // named them.
        let mut carried: HashSet<&str> = scopes.iter().map(String::as_str).collect();
        let fresh: Vec<String> = self
            .scopes_to_add
            .iter()
            .filter(|scope| carried.insert(scope.as_str()))
            .map(String::clone)
            .collect();
        scopes.extend(fresh);
        scopes
    }

    /// Apply what the function asked of the IDENTITY token to the claims the minting
    /// computed for it.
    pub(crate) fn apply_to_id_token(&self, claims: &mut Value) {
        self.id_claims.apply(claims);
    }

    /// Apply what the function asked of the ACCESS token to the claims the minting computed
    /// for it, for a token issued to the app client `client_id`.
    ///
    /// The audience is the one reserved claim the second contract may state on this token,
    /// and only as the app client the token is issued to: "you can't set the `aud` claim of
    /// the access token to any value other than your app client ID" (Amazon Cognito
    /// Developer Guide, "Understanding the pre token generation Lambda trigger"), so a reply
    /// naming another audience states none — no foreign audience reaches the token — exactly
    /// as a reply naming any other reserved claim states nothing.
    pub(crate) fn apply_to_access_token(&self, claims: &mut Value, client_id: &str) {
        self.access_claims.apply(claims);
        let asked_for_the_client = self
            .access_aud
            .as_deref()
            .is_some_and(|audience| audience == client_id);
        if asked_for_the_client {
            if let Some(members) = claims.as_object_mut() {
                members.insert(AUDIENCE_CLAIM.to_string(), Value::from(client_id));
            }
        }
    }
}

/// The audience the `accessTokenGeneration` member `generation` asked the access token to
/// carry, where it asked for one: the one reserved claim that member may state
/// ([`TokenOverrides::apply_to_access_token`] decides whether it is the app client's own).
///
/// An audience is "a string or URI" and the claim "MAY be a single case-sensitive string" or
/// an array of them (RFC 7519 §4.1.3), so a reply that states one audience as a one-entry
/// list has stated that audience.
fn requested_access_aud(generation: &Value) -> Option<String> {
    let stated = generation.get(CLAIMS_TO_ADD_OR_OVERRIDE)?.get(AUDIENCE_CLAIM)?;
    let one = match stated {
        Value::Array(entries) => entries.first()?,
        stated => stated,
    };
    one.as_str()
        .filter(|audience| !audience.is_empty() && audience.len() <= MAX_OVERRIDE_TEXT_BYTES)
        .map(str::to_string)
}

/// The claim an access token states the app client it was issued to in, where a function
/// asked it to ([`requested_access_aud`]).
const AUDIENCE_CLAIM: &str = "aud";

/// The group configuration `details` replaces the user's with, and `None` where it asks for
/// no replacement.
///
/// A member the object does not name contributes nothing, so an EMPTY object replaces the
/// whole configuration with no groups, no roles and no preferred role. An answer that states
/// the member as NOTHING AT ALL asks for no replacement, exactly as one leaving it out does:
/// `null` is the absence of a configuration, not an empty one, so the user's stored
/// memberships stand.
fn group_override(details: &Value) -> Option<GroupOverride> {
    let stated = details.get(GROUP_OVERRIDE_DETAILS)?;
    let members = stated.as_object()?;
    Some(GroupOverride {
        groups: read_text_list(members.get(GROUPS_TO_OVERRIDE)),
        roles: read_text_list(members.get(IAM_ROLES_TO_OVERRIDE)),
        preferred_role: members
            .get(PREFERRED_ROLE)
            .and_then(Value::as_str)
            .filter(|role| !role.is_empty())
            .map(str::to_string),
    })
}

/// The SCOPES a member states as a list, in the order it stated them: the text values of
/// that list ([`read_text_list`]) that are scopes at all ([`is_scope`]). An entry that is not
/// one names no scope to add and none to suppress, so it contributes nothing.
fn read_scope_list(stated: Option<&Value>) -> Vec<String> {
    read_text_list(stated)
        .into_iter()
        .filter(|stated| is_scope(stated))
        .collect()
}

/// The text values a member states as a list, in the order it stated them, bounded by
/// [`MAX_OVERRIDE_ENTRIES`] entries of [`MAX_OVERRIDE_TEXT_BYTES`] each. A member that is
/// absent, is not a list, or carries an entry that is not text, is too long, or is past the
/// entry bound contributes nothing for that entry.
fn read_text_list(stated: Option<&Value>) -> Vec<String> {
    stated
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(Value::as_str)
                .filter(|text| text.len() <= MAX_OVERRIDE_TEXT_BYTES)
                .take(MAX_OVERRIDE_ENTRIES)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The claim values an answer asked for, as this test reads them back.
    fn claims(members: &[(&str, Value)]) -> Map<String, Value> {
        members
            .iter()
            .map(|(name, value)| ((*name).to_string(), value.clone()))
            .collect()
    }

    /// Text values as a list of owned strings.
    fn texts(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    /// Both contracts are read from the member the POOL CONFIGURED, and each member
    /// customises the tokens Amazon Cognito documents it for: the first the identity token
    /// alone, the second both tokens and the access token's scopes.
    #[test]
    fn each_contract_member_customises_the_tokens_it_states() {
        // (case, the contract the pool configured, the response half the function answered
        // with, expected overrides)
        let rows = [
            (
                "a second-contract answer overriding the groups",
                TriggerContract::Second,
                ::serde_json::json!({
                    "claimsAndScopeOverrideDetails": {
                        "groupOverrideDetails": { "groupsToOverride": ["one", "two"] },
                    },
                }),
                TokenOverrides {
                    group_override: Some(GroupOverride {
                        groups: texts(&["one", "two"]),
                        ..GroupOverride::default()
                    }),
                    ..TokenOverrides::none()
                },
            ),
            (
                "a second-contract answer customising both tokens and the scopes",
                TriggerContract::Second,
                ::serde_json::json!({
                    "claimsAndScopeOverrideDetails": {
                        "idTokenGeneration": {
                            "claimsToAddOrOverride": { "tenant": "acme" },
                            "claimsToSuppress": ["email"],
                        },
                        "accessTokenGeneration": {
                            "claimsToAddOrOverride": { "tier": "gold" },
                            "claimsToSuppress": ["custom:legacy"],
                            "scopesToAdd": ["store/read"],
                            "scopesToSuppress": ["store/write"],
                        },
                    },
                }),
                TokenOverrides {
                    id_claims: ClaimOverrides {
                        add_or_override: claims(&[("tenant", Value::from("acme"))]),
                        suppress: texts(&["email"]),
                    },
                    access_claims: ClaimOverrides {
                        add_or_override: claims(&[("tier", Value::from("gold"))]),
                        suppress: texts(&["custom:legacy"]),
                    },
                    scopes_to_add: texts(&["store/read"]),
                    scopes_to_suppress: texts(&["store/write"]),
                    access_aud: None,
                    group_override: None,
                },
            ),
            (
                "a first-contract answer, which customises the identity token alone",
                TriggerContract::First,
                ::serde_json::json!({
                    "claimsOverrideDetails": {
                        "claimsToAddOrOverride": { "tenant": "acme" },
                        "claimsToSuppress": ["email"],
                        "groupOverrideDetails": {
                            "groupsToOverride": ["admins"],
                            "iamRolesToOverride": ["arn:aws:iam::000000000000:role/admins"],
                            "preferredRole": "arn:aws:iam::000000000000:role/admins",
                        },
                    },
                }),
                TokenOverrides {
                    id_claims: ClaimOverrides {
                        add_or_override: claims(&[("tenant", Value::from("acme"))]),
                        suppress: texts(&["email"]),
                    },
                    group_override: Some(GroupOverride {
                        groups: texts(&["admins"]),
                        roles: texts(&["arn:aws:iam::000000000000:role/admins"]),
                        preferred_role: Some(
                            "arn:aws:iam::000000000000:role/admins".to_string(),
                        ),
                    }),
                    ..TokenOverrides::none()
                },
            ),
            (
                "an answer whose group object is empty, which suppresses the groups",
                TriggerContract::Second,
                ::serde_json::json!({
                    "claimsAndScopeOverrideDetails": { "groupOverrideDetails": {} },
                }),
                TokenOverrides {
                    group_override: Some(GroupOverride::default()),
                    ..TokenOverrides::none()
                },
            ),
            (
                "an answer whose group member is nothing at all, which keeps the stored \
                 configuration",
                TriggerContract::Second,
                ::serde_json::json!({
                    "claimsAndScopeOverrideDetails": { "groupOverrideDetails": null },
                }),
                TokenOverrides::none(),
            ),
            (
                "a first-contract answer whose claim values are not text, which carries the \
                 text of them",
                TriggerContract::First,
                ::serde_json::json!({
                    "claimsOverrideDetails": {
                        "claimsToAddOrOverride": {
                            "shade": 7,
                            "active": true,
                            "tenant": "acme",
                        },
                    },
                }),
                TokenOverrides {
                    id_claims: ClaimOverrides {
                        add_or_override: claims(&[
                            ("active", Value::from("true")),
                            ("shade", Value::from("7")),
                            ("tenant", Value::from("acme")),
                        ]),
                        suppress: Vec::new(),
                    },
                    ..TokenOverrides::none()
                },
            ),
            (
                "a second-contract answer under the first contract, whose members that \
                 contract does not define customise nothing",
                TriggerContract::First,
                ::serde_json::json!({
                    "claimsAndScopeOverrideDetails": {
                        "accessTokenGeneration": {
                            "claimsToAddOrOverride": { "hue": "red" },
                            "scopesToAdd": ["store/read"],
                        },
                        "idTokenGeneration": {
                            "claimsToAddOrOverride": { "levels": [1, 2] },
                        },
                    },
                }),
                TokenOverrides::none(),
            ),
            (
                "a first-contract answer under the second contract, whose member that \
                 contract does not define customises nothing",
                TriggerContract::Second,
                ::serde_json::json!({
                    "claimsOverrideDetails": {
                        "claimsToAddOrOverride": { "hue": "red" },
                    },
                }),
                TokenOverrides::none(),
            ),
            (
                "an answer inventing a claim of the namespace this service writes its own in",
                TriggerContract::Second,
                ::serde_json::json!({
                    "claimsAndScopeOverrideDetails": {
                        "idTokenGeneration": {
                            "claimsToAddOrOverride": { "cognito:tier": "forged-by-trigger" },
                        },
                    },
                }),
                TokenOverrides::none(),
            ),
            (
                "an answer asking the access token for an audience",
                TriggerContract::Second,
                ::serde_json::json!({
                    "claimsAndScopeOverrideDetails": {
                        "accessTokenGeneration": {
                            "claimsToAddOrOverride": { "aud": "the-app-client-id" },
                        },
                    },
                }),
                TokenOverrides {
                    access_aud: Some("the-app-client-id".to_string()),
                    ..TokenOverrides::none()
                },
            ),
            (
                "an answer suppressing claims this service generated from the pool's state",
                TriggerContract::Second,
                ::serde_json::json!({
                    "claimsAndScopeOverrideDetails": {
                        "idTokenGeneration": {
                            "claimsToSuppress": ["cognito:roles", "cognito:preferred_role"],
                        },
                        "accessTokenGeneration": {
                            // A group claim named for a value as well is still suppressed:
                            // its value is the group member's to state, so the answer gives
                            // it none here.
                            "claimsToAddOrOverride": { "cognito:groups": ["sneaked-in"] },
                            "claimsToSuppress": ["cognito:groups"],
                        },
                    },
                }),
                TokenOverrides {
                    id_claims: ClaimOverrides {
                        add_or_override: Map::new(),
                        suppress: texts(&["cognito:roles", "cognito:preferred_role"]),
                    },
                    access_claims: ClaimOverrides {
                        add_or_override: Map::new(),
                        // The membership claim's suppression cascades to the claims computed
                        // from it ([`MEMBERSHIP_DERIVED_CLAIMS`]), which the identity token
                        // is the one to carry — a token that does not state them loses
                        // nothing by naming them.
                        suppress: texts(&[
                            "cognito:groups",
                            "cognito:preferred_role",
                            "cognito:roles",
                        ]),
                    },
                    ..TokenOverrides::none()
                },
            ),
            (
                "an answer naming reserved claims, which are not a function's to write",
                TriggerContract::Second,
                ::serde_json::json!({
                    "claimsAndScopeOverrideDetails": {
                        "idTokenGeneration": {
                            "claimsToAddOrOverride": { "sub": "someone-else", "cognito:groups": ["x"] },
                            "claimsToSuppress": ["exp", "token_use", "scope"],
                        },
                    },
                }),
                TokenOverrides::none(),
            ),
            (
                "an answer that filled in neither contract member",
                TriggerContract::Second,
                ::serde_json::json!({}),
                TokenOverrides::none(),
            ),
        ];

        for (case, contract, response, expected) in rows {
            let answered = ::serde_json::json!({ RESPONSE: response });
            let read = TokenOverrides::read(&answered, contract);
            assert_eq!(
                read, expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }

    /// One row of [`an_answer_whose_members_are_not_in_their_contracts_form_is_no_answer`]:
    /// the case, the contract the pool configured, the response half the function answered
    /// with, and whether that answer can be read at all.
    struct FormRow {
        case: &'static str,
        contract: TriggerContract,
        response: Value,
        unreadable: bool,
    }

    /// Each member of a contract has ONE form, and an answer that states one in another form
    /// is no answer to read: the rows differ along which member is malformed and how.
    #[test]
    fn an_answer_whose_members_are_not_in_their_contracts_form_is_no_answer() {
        let rows = [
            FormRow {
                case: "a group list answered as one name",
                contract: TriggerContract::Second,
                response: ::serde_json::json!({
                    "claimsAndScopeOverrideDetails": {
                        "groupOverrideDetails": { "groupsToOverride": "leads" },
                    },
                }),
                unreadable: true,
            },
            FormRow {
                case: "a preferred role answered as a list of roles",
                contract: TriggerContract::Second,
                response: ::serde_json::json!({
                    "claimsAndScopeOverrideDetails": {
                        "groupOverrideDetails": {
                            "preferredRole": ["arn:aws:iam::000000000000:role/leads"],
                        },
                    },
                }),
                unreadable: true,
            },
            FormRow {
                case: "a first-contract claim value answered as an object",
                contract: TriggerContract::First,
                response: ::serde_json::json!({
                    "claimsOverrideDetails": {
                        "claimsToAddOrOverride": { "shade": { "hue": "red" } },
                    },
                }),
                unreadable: true,
            },
            FormRow {
                case: "the same value under the second contract, which carries any JSON",
                contract: TriggerContract::Second,
                response: ::serde_json::json!({
                    "claimsAndScopeOverrideDetails": {
                        "idTokenGeneration": {
                            "claimsToAddOrOverride": { "shade": { "hue": "red" } },
                        },
                    },
                }),
                unreadable: false,
            },
            FormRow {
                case: "a malformed member of the contract the pool did NOT configure",
                contract: TriggerContract::First,
                response: ::serde_json::json!({
                    "claimsAndScopeOverrideDetails": {
                        "groupOverrideDetails": { "groupsToOverride": "leads" },
                    },
                }),
                unreadable: false,
            },
            FormRow {
                case: "a claim-name list answered as one name",
                contract: TriggerContract::First,
                response: ::serde_json::json!({
                    "claimsOverrideDetails": { "claimsToSuppress": "email" },
                }),
                unreadable: true,
            },
            FormRow {
                case: "a scope list answered as one scope",
                contract: TriggerContract::Second,
                response: ::serde_json::json!({
                    "claimsAndScopeOverrideDetails": {
                        "accessTokenGeneration": { "scopesToAdd": "store/read" },
                    },
                }),
                unreadable: true,
            },
            FormRow {
                case: "a contract member answered as a list",
                contract: TriggerContract::Second,
                response: ::serde_json::json!({ "claimsAndScopeOverrideDetails": [] }),
                unreadable: true,
            },
            FormRow {
                case: "an answer in the form each contract defines",
                contract: TriggerContract::Second,
                response: ::serde_json::json!({
                    "claimsAndScopeOverrideDetails": {
                        "groupOverrideDetails": {
                            "groupsToOverride": ["leads"],
                            "preferredRole": "arn:aws:iam::000000000000:role/leads",
                        },
                        "accessTokenGeneration": { "scopesToAdd": ["store/read"] },
                    },
                }),
                unreadable: false,
            },
        ];

        for row in rows {
            let answered = ::serde_json::json!({ RESPONSE: row.response });
            let read = answer_is_unreadable(&answered, row.contract);
            assert_eq!(
                read, row.unreadable,
                "case {:?}: expected unreadable={}, got {read}",
                row.case, row.unreadable
            );
        }
    }

    /// The access token's audience is the one reserved claim the second contract may state,
    /// and only as the app client the token is issued to: no foreign audience reaches it.
    #[test]
    fn the_access_tokens_audience_is_the_app_client_or_nothing() {
        // (case, the audience the answer asked for, the audience the token carries)
        let rows = [
            (
                "the app client's own id",
                ::serde_json::json!("the-app-client-id"),
                Some(Value::from("the-app-client-id")),
            ),
            (
                "the same id as the one-entry list a JWT audience may be",
                ::serde_json::json!(["the-app-client-id"]),
                Some(Value::from("the-app-client-id")),
            ),
            (
                "another audience, which no access token of this client may state",
                ::serde_json::json!("someone-elses-api"),
                None,
            ),
            (
                "another audience as a one-entry list",
                ::serde_json::json!(["someone-elses-api"]),
                None,
            ),
        ];
        for (case, asked, expected) in rows {
            let overrides = TokenOverrides::read(
                &::serde_json::json!({
                    RESPONSE: {
                        "claimsAndScopeOverrideDetails": {
                            "accessTokenGeneration": {
                                "claimsToAddOrOverride": { "aud": asked },
                            },
                        },
                    },
                }),
                TriggerContract::Second,
            );
            let mut claims = ::serde_json::json!({ "token_use": "access" });
            overrides.apply_to_access_token(&mut claims, "the-app-client-id");
            let got = claims.get(AUDIENCE_CLAIM).cloned();
            assert_eq!(
                got, expected,
                "case {case:?}: expected aud to be {expected:?}, got {got:?}"
            );
        }
    }

    /// One row of the scope table: what the answer adds, what it suppresses, and the
    /// scopes the minted access token must then be authorized for.
    struct ScopeRow {
        case: &'static str,
        add: &'static [&'static str],
        suppress: &'static [&'static str],
        expected: &'static [&'static str],
    }

    /// A scope list is the grant's, plus what the answer added, less what it suppressed —
    /// and a scope in both members is added, as a claim in both is.
    #[test]
    fn the_access_scopes_are_the_grants_plus_added_less_suppressed() {
        let rows = [
            ScopeRow {
                case: "an answer changing no scope",
                add: &[],
                suppress: &[],
                expected: &["granted"],
            },
            ScopeRow {
                case: "an answer adding one",
                add: &["store/read"],
                suppress: &[],
                expected: &["granted", "store/read"],
            },
            ScopeRow {
                case: "an answer suppressing the grant's own",
                add: &[],
                suppress: &["granted"],
                expected: &[],
            },
            ScopeRow {
                case: "an answer adding one it already carries",
                add: &["granted"],
                suppress: &[],
                expected: &["granted"],
            },
            ScopeRow {
                case: "an answer that both adds and suppresses one",
                add: &["store/read"],
                suppress: &["store/read"],
                expected: &["granted", "store/read"],
            },
        ];

        for row in rows {
            let overrides = TokenOverrides {
                scopes_to_add: texts(row.add),
                scopes_to_suppress: texts(row.suppress),
                ..TokenOverrides::none()
            };
            let scopes = overrides.access_scopes(texts(&["granted"]));
            assert_eq!(
                scopes,
                texts(row.expected),
                "case {:?}: expected {:?}, got {scopes:?}",
                row.case,
                row.expected
            );
        }
    }

    /// Applying an answer to a token's claims: a suppressed claim goes, an overridden one
    /// carries the function's own JSON, and a claim in both members is the added one.
    #[test]
    fn applying_an_answer_rewrites_only_the_claims_it_names() {
        let overrides = TokenOverrides::read(
            &::serde_json::json!({
                RESPONSE: {
                    "claimsAndScopeOverrideDetails": {
                        "idTokenGeneration": {
                            "claimsToAddOrOverride": {
                                "tenant": "acme",
                                "seats": 3,
                                "email": "override@example.test",
                            },
                            "claimsToSuppress": ["email", "nickname", "sub"],
                        },
                    },
                },
            }),
            TriggerContract::Second,
        );
        let mut claims = ::serde_json::json!({
            "sub": "the-users-own-id",
            "email": "stored@example.test",
            "nickname": "stored",
        });
        overrides.apply_to_id_token(&mut claims);

        // (case, claim, expected value)
        let expected = [
            (
                "a claim the answer gave a value for",
                "tenant",
                Some(Value::from("acme")),
            ),
            (
                "a claim the answer stated as a number",
                "seats",
                Some(Value::from(3)),
            ),
            (
                "a claim named for suppression and for a value",
                "email",
                Some(Value::from("override@example.test")),
            ),
            ("a suppressed claim", "nickname", None),
            (
                "a reserved claim the answer named",
                "sub",
                Some(Value::from("the-users-own-id")),
            ),
        ];
        for (case, claim, want) in expected {
            let got = claims.get(claim).cloned();
            assert_eq!(
                got, want,
                "case {case:?}: expected {claim} to be {want:?}, got {got:?}"
            );
        }
    }

    /// Every list and map an answer carries is read up to its bound and no further, so the
    /// work one answer puts through the minting is a constant: entries past
    /// [`MAX_OVERRIDE_ENTRIES`], text past [`MAX_OVERRIDE_TEXT_BYTES`] and a claim value
    /// past [`MAX_CLAIM_VALUE_BYTES`] are not read.
    #[test]
    fn an_answer_is_read_only_up_to_its_bounds() {
        // Each member is answered with one entry MORE than its bound, one entry of text
        // one byte too long, and one claim value one byte too long.
        let over_the_entry_bound: Vec<String> = (0..MAX_OVERRIDE_ENTRIES + 1)
            .map(|index| format!("scope-{index}"))
            .collect();
        let too_long_text = "g".repeat(MAX_OVERRIDE_TEXT_BYTES + 1);
        let too_long_value = "v".repeat(MAX_CLAIM_VALUE_BYTES + 1);
        let mut claims_asked = Map::new();
        claims_asked.insert("kept".to_string(), Value::from("x"));
        claims_asked.insert("too-long".to_string(), Value::from(too_long_value));
        claims_asked.insert(too_long_text.clone(), Value::from("x"));
        let overrides = TokenOverrides::read(
            &::serde_json::json!({
                RESPONSE: {
                    "claimsAndScopeOverrideDetails": {
                        "idTokenGeneration": { "claimsToAddOrOverride": claims_asked },
                        "accessTokenGeneration": { "scopesToAdd": over_the_entry_bound },
                        "groupOverrideDetails": {
                            "groupsToOverride": ["kept-group", too_long_text.clone()],
                        },
                    },
                },
            }),
            TriggerContract::Second,
        );

        assert_eq!(
            overrides.scopes_to_add.len(),
            MAX_OVERRIDE_ENTRIES,
            "case \"a list past the entry bound\": expected {MAX_OVERRIDE_ENTRIES} entries, \
             got {}",
            overrides.scopes_to_add.len()
        );
        let groups = overrides
            .group_override
            .as_ref()
            .map(|replacement| replacement.groups.clone())
            .unwrap_or_default();
        assert_eq!(
            groups,
            vec!["kept-group".to_string()],
            "case \"a list entry longer than any name the model admits\": expected only the \
             entry inside the bound, got {groups:?}"
        );
        let claims: Vec<&String> = overrides.id_claims.add_or_override.keys().collect();
        assert_eq!(
            claims,
            vec![&"kept".to_string()],
            "case \"a claim map with an oversized name and an oversized value\": expected \
             only the claim inside both bounds, got {claims:?}"
        );
    }
}
