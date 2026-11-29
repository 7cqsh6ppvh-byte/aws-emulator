// SPDX-License-Identifier: CC0-1.0

//! Where a suggested domain name comes from: the names this registrar offers a caller who
//! asked for alternatives to one name.
//!
//! `GetDomainSuggestions` "returns a list of suggested domain names", and the member a
//! caller submits is "[a] domain name that you want to use as the basis for a list of
//! possible domain names". So a suggestion is DERIVED from the requested name, and the two
//! derivations a registrar offers are the two this module computes:
//!
//! * the requested second-level label under ANOTHER top-level domain this registrar
//!   offers — the same name somewhere else;
//! * the requested label with a short affix, under the requested top-level domain and then
//!   under the others — a near name under the suffix the caller asked for.
//!
//! Because the submitted name is only a BASIS, it is read for what can be derived from it
//! rather than resolved as a domain this registrar could act on ([`resolve_suggestion_seed`]):
//! a syntactically well-formed value always yields a basis, and a value whose suffix is one
//! no registry delegates contributes no suffix of its own — the names are then offered under
//! the registrar's catalogue of suffixes alone.
//!
//! Which suffixes those are, and in which order, is this module's own ordered catalogue
//! ([`suggestion_tlds`]): a price table is keyed by TLD name, and the order names happen to
//! sort in is not the order a registrar offers them in.
//!
//! Three properties hold of every name this produces, because each is something a caller
//! can act on:
//!
//! * it is a name a registry would accept — every candidate goes through
//!   [`crate::state::resolve_domain_name`], so a suggestion is always a name the caller can
//!   turn round and pass to `CheckDomainAvailability` or `RegisterDomain`;
//! * it is never the requested name itself, and never a repeat of an earlier suggestion;
//! * the list is the same on every call for one requested name, because it is computed from
//!   that name and from fixed tables rather than from anything that varies per request.
//!
//! Whether a name is AVAILABLE, and what it costs, is not decided here: that is the
//! registry's answer ([`crate::state::ComAmazonawsRoute53domainsRoute53domainsV20140515State::is_registered`]
//! and [`crate::state::standard_registration_price`]), so a suggestion's `Availability`
//! cannot disagree with `CheckDomainAvailability`'s for the same name.

use crate::state::{
    registrable_suffix_of, request_problem, resolve_domain_name, validate_domain_syntax,
    DomainNameError, STANDARD_REGISTRATION_RATES,
};
use std::collections::BTreeSet;

// ---------------------------------------------------------------------------
// How many suggestions one call may ask for
// ---------------------------------------------------------------------------

/// The fewest suggestions a request may ask for, as a count of names.
/// `SuggestionCount`'s own documentation: "Specify a value between 1 and 50."
pub const MIN_SUGGESTION_COUNT: usize = 1;
/// The most suggestions a request may ask for — the other end of the range
/// `SuggestionCount` documents (see [`MIN_SUGGESTION_COUNT`]).
pub const MAX_SUGGESTION_COUNT: usize = 50;

/// How many names the request asked for, or `None` when `SuggestionCount` is outside the
/// range the member documents.
///
/// A negative value is outside it by the same rule: the member is a number of names, so a
/// value below the documented minimum is no count at all, whichever side of zero it sits.
pub fn wanted_suggestions(requested: i32) -> Option<usize> {
    usize::try_from(requested)
        .ok()
        .filter(|count| (MIN_SUGGESTION_COUNT..=MAX_SUGGESTION_COUNT).contains(count))
}

/// The message the `InvalidInput` refusal of a `SuggestionCount` outside the documented
/// range carries.
///
/// The model declares no `@range` on the member, so the rule is the one the member's
/// documentation states — "Specify a value between 1 and 50" — and this service enforces
/// it as a problem with the REQUEST, stated in the envelope it words those in
/// ([`request_problem`]). The refusal states that rule and nothing about the particular
/// value: it names the count in prose and the two documented bounds, and does not echo
/// what the request carried, so one submitted value cannot reach the message.
pub fn suggestion_count_message() -> String {
    request_problem(&format!(
        "Suggestion count must be a value between {MIN_SUGGESTION_COUNT} and \
         {MAX_SUGGESTION_COUNT}"
    ))
}

// ---------------------------------------------------------------------------
// Which suffixes a name is suggested under
// ---------------------------------------------------------------------------

/// The top-level domains this registrar puts FIRST when it offers a label somewhere else,
/// most commonly registered first.
///
/// Membership of the catalogue is not stated here — it is the registrar's own catalogue of
/// suffixes, the keys of [`STANDARD_REGISTRATION_RATES`], which [`suggestion_tlds`] appends
/// in full. What this table states is only the ORDER the leading ones are offered in: a
/// price table is keyed by TLD name so that a rate can be looked up, and the order TLD
/// names happen to sort in says nothing about which suffix a registrant is most likely to
/// want. `.com`, `.net` and `.org` lead because they are the generic suffixes a registrar
/// offers an alternative under first (they are also the suffixes this registry seeds its
/// third-party registrations across, `crate::state::seeded_registrations`), followed by the
/// other open generic suffixes and then the country-code ones.
const LEADING_SUGGESTION_TLDS: &[&str] = &[
    "com", "net", "org", "info", "biz", "co", "io", "me", "dev", "app", "cloud", "xyz", "us",
];

/// The top-level domains this registrar offers a suggested name under, in the order it
/// offers them.
///
/// [`LEADING_SUGGESTION_TLDS`] first, then every remaining suffix the registrar's catalogue
/// carries, so the two can never drift apart: a suffix added to the price table is offered
/// too, and one named in the leading order is never offered twice.
pub fn suggestion_tlds() -> Vec<&'static str> {
    let mut tlds: Vec<&'static str> = LEADING_SUGGESTION_TLDS.to_vec();
    for (tld, _) in STANDARD_REGISTRATION_RATES {
        if !tlds.iter().any(|offered| offered == tld) {
            tlds.push(tld);
        }
    }
    tlds
}

// ---------------------------------------------------------------------------
// The basis a request hands the derivation
// ---------------------------------------------------------------------------

/// What a `GetDomainSuggestions` request's `DomainName` contributes to the names derived
/// from it: the label to vary, and the suffix the caller asked under when that suffix is one
/// a registry delegates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestionSeed {
    /// The second-level label the suggestions are built from, lower-cased.
    label: String,
    /// The registrable suffix the submitted name sits under, or `None` when no tail of it
    /// is a suffix a registry delegates — in which case the caller asked under a suffix
    /// this registrar cannot offer a name under at all, and only the catalogue's suffixes
    /// are suggested.
    tld: Option<String>,
}

impl SuggestionSeed {
    /// The label the suggestions are built from.
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The registrable suffix the request asked under, when it has one.
    pub fn tld(&self) -> Option<&str> {
        self.tld.as_deref()
    }
}

/// Read a `GetDomainSuggestions` request's `DomainName` as the BASIS for the names to
/// derive from it.
///
/// The member is "[a] domain name that you want to use as the basis for a list of possible
/// domain names", so the only thing it has to be is a domain name: the value goes through
/// the syntax rule ([`validate_domain_syntax`]) and nothing else, and a syntax problem is
/// the only refusal ([`DomainNameError::Invalid`]). Whether a registry delegates under its
/// suffix decides what the basis CONTAINS rather than whether the call is answered:
///
/// * a value with a registrable suffix ([`registrable_suffix_of`]) contributes that suffix
///   and the label immediately in front of it, so the caller's own suffix is among the ones
///   suggested under and a name below the registrable level (`a.b.example.com`) is read at
///   its registrable boundary;
/// * a value whose suffix no registry delegates contributes its first label alone, and the
///   names are offered under the registrar's catalogue only — there is no registrable name
///   under that suffix to offer.
///
/// This is deliberately NOT [`resolve_domain_name`], which every operation that acts ON a
/// domain applies: a basis is not a domain this registrar has to be able to sell.
pub fn resolve_suggestion_seed(raw: &str) -> Result<SuggestionSeed, DomainNameError> {
    let name = validate_domain_syntax(raw)?;
    // A registrable suffix with at least one label in front of it: the label in front is
    // the basis, and the suffix is the one the caller asked under. A value that is nothing
    // but a public suffix has no label in front of it, so it falls to the branch below.
    if let Some(head) = registrable_suffix_of(&name)
        .and_then(|suffix| name.len().checked_sub(suffix.len() + 1))
        .map(|boundary| &name[..boundary])
        .filter(|head| !head.is_empty())
    {
        let suffix = name[head.len() + 1..].to_string();
        let label = head.split('.').next_back().unwrap_or(head).to_string();
        return Ok(SuggestionSeed {
            label,
            tld: Some(suffix),
        });
    }
    Ok(SuggestionSeed {
        label: name.split('.').next().unwrap_or(&name).to_string(),
        tld: None,
    })
}

// ---------------------------------------------------------------------------
// How a label is varied
// ---------------------------------------------------------------------------

/// The words this registrar puts IN FRONT of the requested label when suggesting a near
/// name under a suffix the label is taken under.
///
/// Which words those are is this emulator's own choice — Route 53 publishes no list — so
/// they are a fixed table for the same reason the per-TLD rates are one: the suggestions
/// for a name are then the same on every call. They are short, lower-case, letters only,
/// so a variant of a well-formed label is itself a well-formed label.
const SUGGESTION_PREFIXES: &[&str] = &["my", "the", "get", "go", "try"];

/// The words this registrar puts AFTER the requested label, on the same terms as
/// [`SUGGESTION_PREFIXES`].
const SUGGESTION_SUFFIXES: &[&str] = &[
    "app", "group", "hq", "now", "online", "shop", "site", "world",
];

/// The variants of `label`: each prefix in front of it, then each suffix after it, in table
/// order, so the sequence is the same on every call.
fn label_variants(label: &str) -> impl Iterator<Item = String> + '_ {
    SUGGESTION_PREFIXES
        .iter()
        .map(move |prefix| format!("{prefix}{label}"))
        .chain(
            SUGGESTION_SUFFIXES
                .iter()
                .map(move |suffix| format!("{label}{suffix}")),
        )
}

/// Add `candidate` to `offered` unless it is not a registrable name, or a name already
/// offered.
///
/// A candidate is kept only if [`resolve_domain_name`] accepts it — a variant can run a
/// label past the length DNS allows one, and a registrar cannot suggest a name no registry
/// would delegate — and it is kept in the resolved (lower-cased) form, which is the form
/// every other domain-name answer in this crate is stated in.
fn offer(candidate: &str, seen: &mut BTreeSet<String>, offered: &mut Vec<String>) {
    let Ok(resolved) = resolve_domain_name(candidate) else {
        return;
    };
    if seen.insert(resolved.clone()) {
        offered.push(resolved);
    }
}

/// The names this registrar suggests for the basis `seed`, most similar first and each one
/// registrable, unique and different from the name the request submitted.
///
/// The order is the order the derivations are stated in the module documentation: the same
/// label under the top-level domains this registrar offers ([`suggestion_tlds`], in the
/// order it offers them), then the label's variants under the top-level domain the caller
/// asked under, then those variants under the offered ones. It is a bounded list — the TLD
/// catalogue and the variant tables are all fixed — so a caller asking for the documented
/// maximum is answered from it without the list ever having to grow with the request.
///
/// A seed whose own suffix is not one a registry delegates contributes no suffix to suggest
/// under ([`resolve_suggestion_seed`]), so its label is offered under the catalogue alone:
/// there is no registrable name under that suffix to offer.
pub fn suggestion_candidates(seed: &SuggestionSeed) -> Vec<String> {
    let label = seed.label();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    // The name the caller asked about is never suggested back: the caller asked for
    // alternatives to it.
    if let Some(tld) = seed.tld() {
        seen.insert(format!("{label}.{tld}"));
    }
    let mut offered: Vec<String> = Vec::new();

    // The top-level domains this registrar offers, other than the one asked under.
    let others: Vec<&str> = suggestion_tlds()
        .into_iter()
        .filter(|other| seed.tld().is_none_or(|tld| !other.eq_ignore_ascii_case(tld)))
        .collect();

    for other in &others {
        offer(&format!("{label}.{other}"), &mut seen, &mut offered);
    }
    // Only when the caller asked under a suffix a registry delegates: a variant under a
    // suffix nobody registers under is not a name a caller could take to the registry.
    if let Some(tld) = seed.tld() {
        for variant in label_variants(label) {
            offer(&format!("{variant}.{tld}"), &mut seen, &mut offered);
        }
    }
    for other in &others {
        for variant in label_variants(label) {
            offer(&format!("{variant}.{other}"), &mut seen, &mut offered);
        }
    }
    offered
}
