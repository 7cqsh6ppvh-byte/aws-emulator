// SPDX-License-Identifier: CC0-1.0

//! The alias a trust anchor, a profile or a certificate revocation list carries, and the
//! three forms a request may ADDRESS one of them by.
//!
//! An alias is a second, caller-chosen name for one resource. It is optional, it is unique
//! among the resources of its own kind in the account and Region, and it publishes a second
//! ARN for the resource it is attached to — "The alias ARN of the profile, in the form
//! `arn:partition:rolesanywhere:region:account:alias/profile/alias-name`. Present only if
//! the profile has an alias. You can use the alias ARN in place of the resource ID or ARN in
//! the request parameters whose descriptions say that they accept an alias ARN"
//! (`smithy_query(query="shape", shape="ProfileDetail")`, member `aliasArn`).
//!
//! So two rules live here, each in one place:
//!
//! 1. **what a write may leave on a resource** — [`alias_write`], which reads the
//!    `aliasName` a create or an update submitted and answers with the alias the resource
//!    holds afterwards, or with the sentence the refusal carries. Every operation that
//!    accepts the member judges it through that one function, so one alias name is accepted
//!    or refused identically wherever it enters.
//! 2. **what a request addresses** — [`ComAmazonawsRolesanywhereRolesanywhereState::profile_key`]
//!    and its two siblings, which resolve the resource id, the resource ARN and the alias ARN
//!    the identifier members accept ("The profile to act on. You can specify one of the
//!    following: The profile ID. The profile ARN. The alias ARN of the profile."
//!    `smithy_query(query="shape", shape="ScalarProfileRequest")`) to the id the stores are
//!    keyed by.
//!
//! An alias ARN resolves to the resource that holds the alias NOW: reassigning an alias moves
//! the ARN with it, and removing it leaves the ARN naming nothing, which is what makes a
//! request that addresses a resource by an alias nobody holds a miss rather than a hit on the
//! resource that used to hold it.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    region_in_arn, validation_message, ComAmazonawsRolesanywhereRolesanywhereState, CrlRecord,
    ProfileRecord, TrustAnchorRecord, ARN_NAMESPACE, DEFAULT_REGION,
};

/// A kind of resource of this service that carries an id, an ARN and an alias of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResourceKind {
    /// A profile (`arn:…:profile/<id>`, `arn:…:alias/profile/<alias>`).
    Profile,
    /// A trust anchor (`arn:…:trust-anchor/<id>`, `arn:…:alias/trust-anchor/<alias>`).
    TrustAnchor,
    /// A certificate revocation list (`arn:…:crl/<id>`, `arn:…:alias/crl/<alias>`).
    Crl,
}

impl ResourceKind {
    /// The resource segment this kind is published under, which is also the segment its
    /// alias ARN carries after `alias/`: `profile`, `trust-anchor` and `crl`, as the ARN
    /// patterns of `ProfileDetail$aliasArn`, `TrustAnchorDetail$aliasArn` and
    /// `CrlDetail$aliasArn` spell them.
    #[must_use]
    pub const fn arn_segment(self) -> &'static str {
        match self {
            Self::Profile => "profile",
            Self::TrustAnchor => "trust-anchor",
            Self::Crl => "crl",
        }
    }
}

/// The alias ARN an alias of this kind publishes, in `region`:
/// `arn:<partition>:rolesanywhere:<region>:<account>:alias/<segment>/<alias-name>`, the form
/// the `aliasArn` members of this service's three detail shapes document.
#[must_use]
pub fn alias_arn(region: &str, kind: ResourceKind, alias_name: &str) -> String {
    ::engine::emulator_arn(
        ARN_NAMESPACE,
        region,
        &format!("alias/{}/{alias_name}", kind.arn_segment()),
    )
}

/// The alias ARN a stored resource answers to, or `None` while it carries no alias.
///
/// The Region comes from the resource's OWN ARN rather than from the request, so one
/// resource publishes one alias ARN whatever Region a later request is signed for.
#[must_use]
pub fn held_alias_arn(
    resource_arn: &str,
    kind: ResourceKind,
    alias_name: Option<&str>,
) -> Option<String> {
    let alias_name = alias_name?;
    let region = region_in_arn(resource_arn).unwrap_or(DEFAULT_REGION);
    Some(alias_arn(region, kind, alias_name))
}

/// What the `aliasName` of a create or an update asks of the resource it is written to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AliasWrite {
    /// The request carried no `aliasName`: "To keep the current alias, omit this
    /// parameter." (`smithy_query(query="doc", shape="UpdateProfileRequest",
    /// member="aliasName")`). On a create there is no alias to keep, so this leaves none.
    Keep,
    /// The request carried an empty `aliasName`: "To remove the alias, specify an empty
    /// string", and on a create "if you omit this parameter or specify an empty string, the
    /// resource is created without an alias".
    Remove,
    /// The request named an alias the resource is to carry.
    Set(String),
}

impl AliasWrite {
    /// Write this request's alias onto the alias a resource holds, and answer with the alias
    /// it held before — but ONLY when this write changed or removed one.
    ///
    /// That is exactly what the response reports in `previousAliasName`: "The alias that the
    /// resource had before the update request. IAM Roles Anywhere returns this value only in
    /// the response to an update request that changed or removed an existing alias. It isn't
    /// returned when the alias was unchanged, when the resource had no alias before the
    /// request, or by other operations."
    /// (`smithy_query(query="doc", shape="ProfileDetail", member="previousAliasName")`).
    pub fn apply(self, held: &mut Option<String>) -> Option<String> {
        match self {
            Self::Keep => None,
            Self::Remove => held.take(),
            Self::Set(alias_name) => {
                if held.as_deref() == Some(alias_name.as_str()) {
                    return None;
                }
                held.replace(alias_name)
            }
        }
    }
}

/// The prefix AWS reserves for its own aliases: "Alias names that begin with `aws/`, in any
/// combination of uppercase and lowercase letters, are reserved."
/// (`smithy_query(query="doc", shape="CreateProfileRequest", member="aliasName")`).
const RESERVED_ALIAS_PREFIX: &str = "aws/";

/// The member every refusal below names: the one the submitted alias arrived in.
const ALIAS_NAME_MEMBER: &str = "aliasName";

/// `AliasName`'s own `@pattern`, quoted verbatim in a refusal the way the boundary validator
/// quotes a pattern it enforced (`smithy_query(query="shape", shape="AliasName")`).
const ALIAS_NAME_PATTERN: &str = "^(?!.*//)([A-Za-z]([A-Za-z0-9_/-]*[A-Za-z0-9_-])?)?$";

/// The alias the addressed resource holds after this write, or the `message` the write is
/// refused with.
///
/// `submitted` is the request's `aliasName` member, `held` the alias the resource carries now
/// (`None` on a create) and `taken` every alias carried by ANOTHER resource of the same kind.
/// Three rules, all from the member's own documentation
/// (`smithy_query(query="doc", shape="CreateProfileRequest", member="aliasName")`):
///
/// * an alias name "must begin with a letter (A-Z or a-z). It can contain only letters (A-Z
///   and a-z), numbers (0-9), underscores (_), hyphens (-), and forward slashes (/). A
///   forward slash can appear only between two other characters, so an alias name can't end
///   with a forward slash or contain two in a row" — the rule `AliasName`'s `@pattern` states;
/// * a name beginning with the reserved prefix is not a caller's to take;
/// * "The alias name must be unique among resources of the same type in your account and
///   Region. If another resource of the same type already has the alias, the request fails
///   with a `ValidationException`. An invalid or reserved alias name also causes a
///   `ValidationException`."
///
/// Re-submitting the alias a resource already holds is not a collision with itself, because
/// `taken` excludes that resource.
pub fn alias_write(submitted: Option<&str>, taken: &BTreeSet<&str>) -> Result<AliasWrite, String> {
    let Some(submitted) = submitted else {
        return Ok(AliasWrite::Keep);
    };
    if submitted.is_empty() {
        return Ok(AliasWrite::Remove);
    }
    if !is_alias_name(submitted) {
        return Err(validation_message(
            ALIAS_NAME_MEMBER,
            &format!("Member must satisfy regular expression pattern: {ALIAS_NAME_PATTERN}"),
        ));
    }
    if is_reserved_alias_name(submitted) {
        return Err(validation_message(
            ALIAS_NAME_MEMBER,
            &format!("Member must not begin with the reserved prefix {RESERVED_ALIAS_PREFIX}"),
        ));
    }
    if taken.contains(submitted) {
        return Err(format!(
            "The alias {submitted} is already attached to another resource of this type in \
             this account and Region."
        ));
    }
    Ok(AliasWrite::Set(submitted.to_string()))
}

/// Whether `candidate` is a well-formed alias name, i.e. one `AliasName`'s `@pattern` admits.
///
/// Checked here rather than left to the boundary validator because that validator treats a
/// pattern its regex engine cannot compile as satisfied, and this one is written with a
/// negative lookahead.
fn is_alias_name(candidate: &str) -> bool {
    let mut characters = candidate.chars();
    if !characters.next().is_some_and(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    if candidate.contains("//") || candidate.ends_with('/') {
        return false;
    }
    candidate
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '/'))
}

/// Whether `candidate` begins with the reserved prefix, in any combination of cases.
fn is_reserved_alias_name(candidate: &str) -> bool {
    candidate
        .get(..RESERVED_ALIAS_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(RESERVED_ALIAS_PREFIX))
}

/// The ARN a request named a resource of this kind by: the identifier itself when it is
/// already an ARN, else the ARN its id names in `region`.
///
/// Total for every value an identifier member admits, so a refusal and an authorization
/// decision about a request name ONE ARN rather than an ARN nested inside another.
#[must_use]
pub fn addressed_arn(region: &str, kind: ResourceKind, identifier: &str) -> String {
    if identifier.starts_with(ARN_PREFIX) {
        return identifier.to_string();
    }
    ::engine::emulator_arn(
        ARN_NAMESPACE,
        region,
        &format!("{}/{identifier}", kind.arn_segment()),
    )
}

/// What every ARN begins with, and the one thing that tells an identifier's ARN forms from
/// its id form.
const ARN_PREFIX: &str = "arn:";

/// The key of the record `identifier` addresses, or `None` when no stored record of that kind
/// answers to it.
///
/// The three forms the identifier members accept, judged in the one order that makes each
/// total: the resource id, which the store is keyed by; the resource ARN, matched against the
/// one the record was minted with, so an ARN of another account or Region resolves to nothing;
/// and the alias ARN, matched against the one the record publishes NOW.
fn addressed_key<R>(
    identifier: &str,
    records: &BTreeMap<String, R>,
    arn_of: impl Fn(&R) -> &str,
    alias_arn_of: impl Fn(&R) -> Option<String>,
) -> Option<String> {
    if records.contains_key(identifier) {
        return Some(identifier.to_string());
    }
    records
        .iter()
        .find(|(_, record)| {
            arn_of(record) == identifier
                || alias_arn_of(record).is_some_and(|alias_arn| alias_arn == identifier)
        })
        .map(|(key, _)| key.clone())
}

impl ComAmazonawsRolesanywhereRolesanywhereState {
    /// The `profileId` the identifier a request addressed a profile by resolves to. See
    /// [`addressed_key`].
    #[must_use]
    pub fn profile_key(&self, identifier: &str) -> Option<String> {
        addressed_key(
            identifier,
            &self.profiles,
            |record| record.profile_arn.as_str(),
            ProfileRecord::alias_arn,
        )
    }

    /// The `trustAnchorId` the identifier a request addressed a trust anchor by resolves to.
    /// See [`addressed_key`].
    #[must_use]
    pub fn trust_anchor_key(&self, identifier: &str) -> Option<String> {
        addressed_key(
            identifier,
            &self.trust_anchors,
            |record| record.trust_anchor_arn.as_str(),
            TrustAnchorRecord::alias_arn,
        )
    }

    /// The `crlId` the identifier a request addressed a certificate revocation list by
    /// resolves to. See [`addressed_key`].
    #[must_use]
    pub fn crl_key(&self, identifier: &str) -> Option<String> {
        addressed_key(
            identifier,
            &self.crls,
            |record| record.crl_arn.as_str(),
            CrlRecord::alias_arn,
        )
    }

    /// The ARN of the resource this identifier addresses, as that resource itself carries it,
    /// or `None` when no stored resource of this kind answers to the identifier.
    ///
    /// The resource's own ARN rather than one rebuilt from the request, so the Region and the
    /// account are the ones it was created in.
    #[must_use]
    pub fn addressed_resource_arn(&self, kind: ResourceKind, identifier: &str) -> Option<String> {
        match kind {
            ResourceKind::Profile => self
                .profile_key(identifier)
                .and_then(|key| self.profiles.get(&key))
                .map(|record| record.profile_arn.clone()),
            ResourceKind::TrustAnchor => self
                .trust_anchor_key(identifier)
                .and_then(|key| self.trust_anchors.get(&key))
                .map(|record| record.trust_anchor_arn.clone()),
            ResourceKind::Crl => self
                .crl_key(identifier)
                .and_then(|key| self.crls.get(&key))
                .map(|record| record.crl_arn.clone()),
        }
    }

    /// Every alias carried by a resource of this kind other than the one keyed `except`: what
    /// [`alias_write`] judges uniqueness against.
    ///
    /// The addressed resource is excluded so that re-submitting the alias it already holds is
    /// not a collision with itself.
    #[must_use]
    pub fn aliases_in_use(&self, kind: ResourceKind, except: Option<&str>) -> BTreeSet<&str> {
        match kind {
            ResourceKind::Profile => held_aliases(&self.profiles, except, |record| {
                record.alias_name.as_deref()
            }),
            ResourceKind::TrustAnchor => held_aliases(&self.trust_anchors, except, |record| {
                record.alias_name.as_deref()
            }),
            ResourceKind::Crl => {
                held_aliases(&self.crls, except, |record| record.alias_name.as_deref())
            }
        }
    }
}

/// Every alias held by the records of one store, bar the one keyed `except`.
fn held_aliases<'a, R>(
    records: &'a BTreeMap<String, R>,
    except: Option<&str>,
    alias_of: impl Fn(&'a R) -> Option<&'a str>,
) -> BTreeSet<&'a str> {
    records
        .iter()
        .filter(|(key, _)| Some(key.as_str()) != except)
        .filter_map(|(_, record)| alias_of(record))
        .collect()
}
