// SPDX-License-Identifier: CC0-1.0

//! The rules Lightsail holds one request VALUE to, and the sentence each refusal
//! states.
//!
//! Lightsail judges its own input: a value it does not accept earns the modelled
//! `InvalidInputException` — "Lightsail throws this exception when user input does
//! not conform to the validation rules of an input field" — carrying the
//! discriminator for that fault class in `code` and the service's own prose in
//! `message`. No Lightsail operation models the generic Smithy constraint error,
//! so a machine-generated constraint sentence is never an answer this service
//! gives; that is why the members these rules cover carry `skip_validation` on
//! their input shapes (see `crate::ops::types`) and are judged here instead.
//!
//! Each rule is stated once, so every operation that carries the same member
//! refuses the same value the same way. What stays per operation is only the
//! fixed text the service words that operation's refusal with, which the handler
//! supplies.

/// Whether `name` is a resource name.
///
/// The rule is the modelled `ResourceName` pattern `^\w[\w\-]*\w$`
/// (`smithy_query(query="shape",shape="ResourceName")`), which is the same rule
/// the service states in prose: at least two characters, a word character at each
/// end, and nothing between them but word characters and the hyphen.
pub fn is_resource_name(name: &str) -> bool {
    let mut characters = name.chars();
    // `^\w` and `\w$` are two DIFFERENT characters: a one-character value
    // satisfies neither the pattern nor the two-character minimum the service
    // states, so taking the first and then the last from the same iterator is
    // what rejects it.
    let (Some(first), Some(last)) = (characters.next(), characters.next_back()) else {
        return false;
    };
    is_word_character(first)
        && is_word_character(last)
        && characters.all(|middle| is_word_character(middle) || middle == '-')
}

/// Whether `character` is one of the `\w` class the pattern's two ends admit: an
/// alphanumeric or the underscore, the characters the service's own sentence
/// names.
fn is_word_character(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}

/// The refusal a value that is no resource name earns, and `None` while
/// [`is_resource_name`] holds.
///
/// The sentence after the name is the service's fixed text, which states the
/// naming rule in words rather than leaking the pattern; the one variable part is
/// the rejected value, copied from the request.
pub fn invalid_resource_name_refusal(name: &str) -> Option<String> {
    (!is_resource_name(name)).then(|| {
        format!(
            "{name} is not a valid resource name. Resource names must be at least 2 characters \
             long and contain only alphanumerics, -, _, and ."
        )
    })
}

/// The lowest granularity, in seconds, a metric read may ask for.
///
/// Source: the modelled `MetricPeriod` range, `@range(min: 60, max: 86400)`
/// (`smithy_query(query="shape",shape="MetricPeriod")`), which every metric
/// reader's `period` member targets.
pub const METRIC_PERIOD_MIN_SECONDS: i32 = 60;

/// The highest granularity a metric read may ask for; see
/// [`METRIC_PERIOD_MIN_SECONDS`].
pub const METRIC_PERIOD_MAX_SECONDS: i32 = 86_400;

/// Whether `period` is a granularity the modelled `MetricPeriod` range admits.
pub fn is_metric_period(period: i32) -> bool {
    (METRIC_PERIOD_MIN_SECONDS..=METRIC_PERIOD_MAX_SECONDS).contains(&period)
}

/// The refusal a `period` outside the modelled range earns, and `None` while
/// [`is_metric_period`] holds.
///
/// The sentence states both bounds of the range, and `bounds_joiner` is the word
/// the refusing operation puts between them: the service does not word this
/// sentence identically on every reader — the bucket metric read joins the two
/// bounds with "and" and the distribution metric read with "to" — so the joiner
/// stays with the operation while the bounds and the rest of the sentence are
/// owned here.
pub fn invalid_metric_period_refusal(period: i32, bounds_joiner: &str) -> Option<String> {
    (!is_metric_period(period)).then(|| {
        format!(
            "Invalid period, must be between {METRIC_PERIOD_MIN_SECONDS} {bounds_joiner} \
             {METRIC_PERIOD_MAX_SECONDS}."
        )
    })
}

/// The refusal a `period` inside the modelled range that is not a whole number of
/// minutes earns, and `None` while it is one.
///
/// A second rule on the same member, and a separate sentence: the range says how
/// far apart the granularity may be, this says where it may fall. The granularity
/// is [`super::PERIOD_GRANULARITY_SECONDS`], the one this service holds every
/// metric read to — a window cut at anything else has no sample that can land in
/// the middle of it.
pub fn non_whole_minute_metric_period_refusal(period: i32) -> Option<String> {
    let granularity = super::PERIOD_GRANULARITY_SECONDS;
    (i64::from(period) % granularity != 0)
        .then(|| format!("Invalid period, must be a multiple of {granularity}."))
}

/// The refusal a `period` a reader states BOTH rules of the member in one
/// sentence earns, and `None` while the value satisfies both: it has to be inside
/// the modelled range and a whole number of minutes.
///
/// The same two rules [`invalid_metric_period_refusal`] and
/// [`non_whole_minute_metric_period_refusal`] state one sentence each: which form
/// a reader answers is the service's fixed text for THAT operation, not a
/// different rule — the container-service metric read is recorded stating the
/// range and the granularity together, so a caller that repairs only the bound is
/// told about the other in the same answer. The bounds and the granularity are
/// owned here either way.
pub fn metric_period_rules_refusal(period: i32) -> Option<String> {
    let granularity = super::PERIOD_GRANULARITY_SECONDS;
    (!is_metric_period(period) || i64::from(period) % granularity != 0).then(|| {
        format!(
            "Period must be between {METRIC_PERIOD_MIN_SECONDS} and \
             {METRIC_PERIOD_MAX_SECONDS} and must be a multiple of {granularity}"
        )
    })
}

/// The members of `required` the request supplied no value for, as
/// `(member name, the value it carried)` pairs in the order the model declares
/// them.
///
/// An EMPTY string is no value: a required member is one the request has to supply,
/// and a member carrying nothing supplies nothing — which is why this rule reaches
/// a value the wire carried at all rather than only one it left out.
pub fn missing_parameters_refusal(required: &[(&str, &str)]) -> Option<String> {
    let missing: Vec<&str> = required
        .iter()
        .filter(|(_, value)| value.is_empty())
        .map(|(member, _)| *member)
        .collect();
    (!missing.is_empty()).then(|| missing_parameters_message(&missing))
}

/// The sentence Lightsail refuses a request that supplied no value for every
/// required member with: fixed text, then the members it is missing, named as the
/// model names them and in the order it declares them.
///
/// Every finding is in the ONE sentence — the service names each missing member
/// rather than stopping at the first — so a caller repairs the whole request from
/// one answer. It is the same sentence whether the member was left out of the
/// request or carried nothing, so it is owned here and reached both from the
/// request boundary ([`crate::service`]) and from a handler.
pub fn missing_parameters_message(members: &[&str]) -> String {
    format!("These parameters are required: {}", members.join(", "))
}

/// The refusal a contact `protocol` outside `supported` earns, and `None` while it
/// is one of them.
///
/// The fixed text is the service's, and the two variable parts are the value the
/// request carried and the whole set it had to choose from — so the caller is
/// told which protocols are usable rather than only that its own choice was not.
pub fn unsupported_contact_protocol_refusal(protocol: &str, supported: &[&str]) -> Option<String> {
    (!supported.contains(&protocol)).then(|| {
        format!(
            "The contact protocol {protocol} is not supported. The valid contact protocol \
             values are [{}].",
            supported.join(", ")
        )
    })
}
