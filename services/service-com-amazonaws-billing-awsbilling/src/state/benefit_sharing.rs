// SPDX-License-Identifier: CC0-1.0

//! The preferences that belong to ONE Reserved Instance or Savings Plan: which
//! feature's preferences those are, how a request identifies the benefit they
//! belong to, and which preference keys are that benefit's.
//!
//! The model scopes this feature's preferences to a single benefit from both
//! sides. The write says "For `BENEFIT_LEVEL_SHARING`, all keys must reference
//! the same Reserved Instance or Savings Plan", and every key it lists is
//! `benefit/{ri|sp}/{benefitId}/sharing/…`
//! (`UpdateBillingPreferencesRequest$billingPreferencesPerKey`). The read says
//! "For `BENEFIT_LEVEL_SHARING`, this filter is required. Specify exactly one
//! value that identifies the Reserved Instance (RI) or Savings Plan (SP), in
//! the form `benefit/{ri|sp}/{benefitId}`"
//! (`GetBillingPreferencesRequest$filters`). Both from
//! `smithy_query(query="shape", shape="GetBillingPreferencesRequest")` and
//! `shape="UpdateBillingPreferencesRequest"`.
//!
//! So the value such a read carries is not a whole preference key: it
//! IDENTIFIES the benefit, and the keys it selects are the keys scoped under
//! that identifier. The two cannot be the same thing — a documented key of this
//! feature carries a Cost Category ARN, which the modelled
//! `BillingFeatureFilterValue` (`^[a-zA-Z0-9-/]+$`, 1..100 characters) cannot
//! spell at all.
//!
//! A feature whose preferences belong to a resource rather than to the account
//! is therefore read by NAMING that resource; the per-feature rule lives here so
//! the read that applies it and any writer of such a key read the key form one
//! way.

/// `BENEFIT_LEVEL_SHARING`, the `BillingFeature` whose preferences belong to one
/// Reserved Instance or Savings Plan rather than to the account
/// (`BILLING_FEATURE_VALUES` in `ops::types`).
pub const BENEFIT_LEVEL_SHARING_FEATURE: &str = "BENEFIT_LEVEL_SHARING";

/// The first segment of a benefit identifier and of every preference key under
/// it, from the documented `benefit/{ri|sp}/{benefitId}` form.
pub const BENEFIT_KEY_PREFIX: &str = "benefit";

/// The kinds of benefit the documented form admits: a Reserved Instance (`ri`)
/// or a Savings Plan (`sp`).
pub const BENEFIT_KINDS: &[&str] = &["ri", "sp"];

/// The form a value identifying a benefit takes, as the modelled `filters` doc
/// spells it — the form a refusal names.
pub const BENEFIT_IDENTIFIER_FORM: &str = "benefit/{ri|sp}/{benefitId}";

/// Separates the segments of a benefit identifier and of a preference key under
/// it.
const KEY_SEGMENT_SEPARATOR: char = '/';

/// The segment every documented preference key of a benefit carries right after
/// the benefit identifier: each of them is
/// `benefit/{ri|sp}/{benefitId}/sharing/…`.
pub const BENEFIT_SHARING_SEGMENT: &str = "sharing";

/// The form a PREFERENCE KEY of a benefit takes, as the documented keys spell
/// it — the form a refusal names.
///
/// The model documents three such keys —
/// `…/sharing/costCategoryArn/{costCategoryArn}`,
/// `…/sharing/ruleName/{ruleName}` and
/// `…/sharing/mode/{prioritized|restricted}`
/// (`UpdateBillingPreferencesRequest$billingPreferencesPerKey`) — and they
/// share one shape: the identifier of the benefit the key belongs to, then the
/// attribute of its sharing the key sets, then the value that attribute takes.
pub const BENEFIT_KEY_FORM: &str = "benefit/{ri|sp}/{benefitId}/sharing/{attribute}/{value}";

/// How many segments [`BENEFIT_KEY_FORM`] fixes: the three of the identifier,
/// the `sharing` segment, the attribute, and then the value — which is the rest
/// of the key, since a documented value (a Cost Category ARN) carries separators
/// of its own.
const BENEFIT_KEY_SEGMENTS: usize = 6;

/// The benefit a preference key belongs to and the attribute of its sharing the
/// key sets, for a key in the documented [`BENEFIT_KEY_FORM`]; `None` for a key
/// outside that form.
///
/// The benefit comes back as the identifier [`benefit_identifier`] reads, so the
/// key a write sets and the value a read names are compared as the same thing.
/// Everything after the attribute is that attribute's VALUE: one documented
/// value is a Cost Category ARN, which carries `/` itself, so the value is the
/// rest of the key rather than one segment of it.
pub fn benefit_key_parts(key: &str) -> Option<(&str, &str)> {
    let mut segments = key.splitn(BENEFIT_KEY_SEGMENTS, KEY_SEGMENT_SEPARATOR);
    let prefix = segments.next()?;
    let kind = segments.next()?;
    let benefit_id = segments.next()?;
    let sharing = segments.next()?;
    let attribute = segments.next()?;
    let value = segments.next()?;
    if prefix != BENEFIT_KEY_PREFIX
        || !BENEFIT_KINDS.contains(&kind)
        || benefit_id.is_empty()
        || sharing != BENEFIT_SHARING_SEGMENT
        || attribute.is_empty()
        || value.is_empty()
    {
        return None;
    }
    // The identifier is the first three segments of the key, with the two
    // separators between them — an offset `splitn` has already proved lies
    // inside the key and on a separator, read fallibly so no arithmetic over
    // caller input can reach past its end.
    let identifier = key.get(..prefix.len() + kind.len() + benefit_id.len() + 2)?;
    Some((identifier, attribute))
}

/// Whether a read of `feature` has to NAME the resource whose preferences it
/// reports, so a request that names none selects nothing at all.
///
/// True exactly for the features whose preferences belong to a resource instead
/// of to the account, which is what makes their filter required: a read that
/// omitted it would report every resource's preferences, and the model declares
/// no such answer.
pub fn feature_requires_resource_filter(feature: &str) -> bool {
    is_benefit_scoped_feature(feature)
}

/// Whether `feature`'s preference keys belong to one Reserved Instance or
/// Savings Plan.
pub fn is_benefit_scoped_feature(feature: &str) -> bool {
    feature == BENEFIT_LEVEL_SHARING_FEATURE
}

/// The kind (`ri` or `sp`) and the benefit id a value identifying a benefit
/// names, for a value in the documented `benefit/{ri|sp}/{benefitId}` form;
/// `None` for a value that identifies no benefit.
///
/// Exactly three segments: a value with more names something INSIDE a benefit
/// (a key of it) rather than the benefit, and a value with fewer names no
/// benefit id at all. The id segment identifies the Reserved Instance or
/// Savings Plan, so it has to carry something.
pub fn benefit_identifier(value: &str) -> Option<(&str, &str)> {
    let mut segments = value.split(KEY_SEGMENT_SEPARATOR);
    let prefix = segments.next()?;
    let kind = segments.next()?;
    let benefit_id = segments.next()?;
    if prefix != BENEFIT_KEY_PREFIX
        || !BENEFIT_KINDS.contains(&kind)
        || benefit_id.is_empty()
        || segments.next().is_some()
    {
        return None;
    }
    Some((kind, benefit_id))
}

/// Whether `key` is a preference key of the benefit `identifier` identifies.
///
/// The documented keys of such a benefit are the identifier followed by what the
/// key sets on it (`…/sharing/mode/{prioritized|restricted}`), so a key is that
/// benefit's when it is scoped under the identifier — and the identifier itself
/// is a key of it. A key of a DIFFERENT benefit whose id merely starts with this
/// one's (`benefit/ri/AB` against `benefit/ri/A`) is not: the segment boundary
/// is part of the match.
pub fn key_of_benefit(identifier: &str, key: &str) -> bool {
    key == identifier
        || key
            .strip_prefix(identifier)
            .is_some_and(|rest| rest.starts_with(KEY_SEGMENT_SEPARATOR))
}
