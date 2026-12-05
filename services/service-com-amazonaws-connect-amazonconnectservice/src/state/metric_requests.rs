// SPDX-License-Identifier: CC0-1.0

//! The rules a metric request's own members are held to, and the sentences Amazon Connect
//! states for them.
//!
//! One concern, so one file: the real-time and the historical metric endpoints share the
//! grouping rule, and a rule stated once cannot drift between them. The rules here are the ones
//! the service states in ITS OWN words, so they are applied by the handler rather than at the
//! request boundary (`skip_validation` in `crate::ops::types`), which can only report the member
//! path and the rule it broke:
//!
//! * the number of dimensions a metric request may aggregate by ([`groupings_refusal`],
//!   [`groupings_v2_refusal`]), which the service answers with the sentence it publishes for
//!   that endpoint's limit;
//! * the queue a v1 metric request's filter has to name ([`queue_filter_refusal`]), a rule
//!   `Filters$Queues` states in prose and the service answers in its own whole-sentence
//!   wording; and
//! * the filter list a metric request narrows by ([`filters_refusal`]) — a list that names the
//!   same key twice is refused by NAMING that key, a rule the model states only in prose and one
//!   the service checks ahead of the list's own modelled bound, so a caller repeating a key is
//!   told to de-duplicate rather than to shorten its list.
//!
//! A member value the model itself rules out — a grouping outside the set its enum declares — is
//! a body this service could not read, worded by [`super::invalid_request_body`] like every
//! other such refusal, because the handler is where that value now arrives.

use std::collections::BTreeSet;

use crate::ops::types::{
    FilterV2, Filters, InvalidParameterException, InvalidRequestException, GROUPING_VALUES,
};

use super::invalid_request_body;

/// The modelled `@length` maximum of `com.amazonaws.connect#Groupings`
/// (`smithy_query(query="shape",shape="Groupings")` -> length min 0 max 2): how many dimensions
/// one metric request may aggregate by. It is the LIMIT the sentence below publishes, not a
/// value read off any one request.
pub const GROUPINGS_MAXIMUM: usize = 2;

/// Which of a metric operation's two modelled 400s a refusal of its request members is, so the
/// rule and the order its halves are applied in live here and every endpoint that applies them
/// answers the same class for the same cause.
#[derive(Debug)]
pub enum MetricRequestRefusal {
    /// A value the model itself rules out: the body this service could not read.
    Request(InvalidRequestException),
    /// A limit this service publishes its own sentence for: the parameter that broke it.
    Parameter(InvalidParameterException),
}

/// Connect's refusal for a metric request that asks to aggregate by more dimensions than it
/// admits: the modelled `InvalidParameterException` (HTTP 400) carrying
/// `You can specify a maximum of <n> groupings.`
///
/// Fixed text whose one variable part is [`GROUPINGS_MAXIMUM`], the member's own modelled bound
/// — nothing the request carried is quoted back, neither the grouping list's length nor any
/// value in it.
pub fn too_many_groupings() -> InvalidParameterException {
    InvalidParameterException {
        message: Some(format!(
            "You can specify a maximum of {GROUPINGS_MAXIMUM} groupings."
        )),
    }
}

/// How a metric operation judges the grouping list a request carries, or `None` for a list it
/// can aggregate by.
///
/// A value outside the set the model declares for a grouping is not one this service can read at
/// all, so the whole body is reported as the thing it could not read; a readable list longer
/// than the bound is the limit's own sentence. In that order, because a value the service cannot
/// read is not a value it can count towards a limit.
pub fn groupings_refusal(groupings: Option<&[String]>) -> Option<MetricRequestRefusal> {
    let groupings = groupings?;
    if groupings
        .iter()
        .any(|grouping| !GROUPING_VALUES.contains(&grouping.as_str()))
    {
        return Some(MetricRequestRefusal::Request(invalid_request_body()));
    }
    (groupings.len() > GROUPINGS_MAXIMUM)
        .then(|| MetricRequestRefusal::Parameter(too_many_groupings()))
}

/// The modelled `@length` maximum of `com.amazonaws.connect#GroupingsV2`
/// (`smithy_query(query="shape",shape="GroupingsV2")` -> length min 0 max 4): how many
/// dimensions the v2 metric endpoint may aggregate by. Its member targets an unconstrained
/// string (`GroupingV2`), so the count is the whole rule for that list.
pub const GROUPINGS_V2_MAXIMUM: usize = 4;

/// Connect's refusal for a v2 metric request that asks to aggregate by more dimensions than that
/// endpoint admits: the modelled `InvalidParameterException` (HTTP 400) carrying
/// `You exceeded the maximum of groupings allowed.`
///
/// Entirely fixed text, with no variable part at all — the limit is not spelled out and neither
/// the list's length nor any value in it is quoted back. It is a DIFFERENT sentence from
/// [`too_many_groupings`], which the v1 endpoints state for their own smaller limit; the two are
/// not interchangeable.
pub fn too_many_groupings_v2() -> InvalidParameterException {
    InvalidParameterException {
        message: Some(TOO_MANY_GROUPINGS_V2_MESSAGE.to_string()),
    }
}

/// See [`too_many_groupings_v2`].
pub const TOO_MANY_GROUPINGS_V2_MESSAGE: &str = "You exceeded the maximum of groupings allowed.";

/// How the v2 metric endpoint judges the grouping list a request carries, or `None` for a list it
/// can aggregate by: the count alone, because that list's member admits any string.
pub fn groupings_v2_refusal(groupings: Option<&[String]>) -> Option<InvalidParameterException> {
    let groupings = groupings?;
    (groupings.len() > GROUPINGS_V2_MAXIMUM).then(too_many_groupings_v2)
}

/// The `Message` Amazon Connect's v1 metric endpoints state for a `Filters` that names no
/// queue.
///
/// Entirely fixed text, with no variable part: it names the member the request has to add and
/// quotes nothing it carried. The rule is the one `Filters$Queues` publishes — "You should
/// specify at least one queue, and can specify up to 100 queues per request. The
/// `GetCurrentMetricsData` API in particular requires a queue when you include a `Filter` in
/// your request." (`smithy_query(query="shape",shape="Filters")`) — and `Filters` is a member
/// both v1 endpoints require, so a request of theirs always includes a filter and always has
/// to name a queue in it.
pub const QUEUE_REQUIRED_MESSAGE: &str =
    "You must include at least one QueueId when you include a Filter in your request.";

/// Connect's refusal for a v1 metric request whose filter names no queue: the modelled
/// `InvalidParameterException` (HTTP 400) carrying [`QUEUE_REQUIRED_MESSAGE`].
///
/// The queue list is the parameter the caller has to correct, so the refusal is the parameter
/// class these endpoints answer for a member they cannot act on rather than the invalid
/// REQUEST one, which they reserve for a body they could not read at all.
#[must_use]
pub fn queue_required() -> InvalidParameterException {
    InvalidParameterException {
        message: Some(QUEUE_REQUIRED_MESSAGE.to_string()),
    }
}

/// How a v1 metric operation judges the queues its request's `Filters` names, or `None` for a
/// filter that names at least one.
///
/// A filter holding an empty queue list names no queue either — the list's own modelled
/// `@length` minimum refuses that at the request boundary, so this is the same rule stated
/// once for every way the filter can reach the handler without a queue.
#[must_use]
pub fn queue_filter_refusal(filters: &Filters) -> Option<InvalidParameterException> {
    filters
        .queues
        .as_ref()
        .is_none_or(|queues| queues.is_empty())
        .then(queue_required)
}

/// The modelled `@length` bounds of `com.amazonaws.connect#FiltersV2List`/// (`smithy_query(query="shape",shape="FiltersV2List")` -> length min 1 max 5), which the
/// `FilterKey` doc states in prose as well ("There must be at least 1 key and a maximum 5
/// keys").
pub const FILTERS_V2_MINIMUM: usize = 1;
/// See [`FILTERS_V2_MINIMUM`].
pub const FILTERS_V2_MAXIMUM: usize = 5;

/// Connect's refusal for a filter list that names one key twice: the modelled
/// `InvalidRequestException` (HTTP 400) carrying
/// `Invalid request with duplicate filter: <filterKey>`.
///
/// Fixed text plus one variable part — the repeated key, taken from the request, because WHICH
/// key was repeated is what the caller has to drop.
pub fn duplicate_filter(filter_key: &str) -> InvalidRequestException {
    InvalidRequestException {
        message: Some(format!("Invalid request with duplicate filter: {filter_key}")),
        reason: None,
    }
}

/// Connect's refusal for a filter list outside the bound its member declares: the modelled
/// `InvalidRequestException` (HTTP 400) carrying
/// `Request does not contain a valid list of filters`.
///
/// Entirely fixed text — it reports neither how many filters the request carried nor which of
/// them it read — so the list is named as the one thing the request got wrong and nothing the
/// caller sent is quoted back.
pub fn invalid_filter_list() -> InvalidRequestException {
    InvalidRequestException {
        message: Some(INVALID_FILTER_LIST_MESSAGE.to_string()),
        reason: None,
    }
}

/// See [`invalid_filter_list`].
pub const INVALID_FILTER_LIST_MESSAGE: &str = "Request does not contain a valid list of filters";

/// The first `FilterKey` `filters` carries more than once, in the order the request listed them,
/// or `None` when every key is distinct. A filter that names no key at all is not a key, so it
/// neither repeats nor is repeated.
#[must_use]
pub fn duplicate_filter_key(filters: &[FilterV2]) -> Option<&str> {
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    filters.iter().find_map(|filter| {
        let key = filter.filter_key.as_deref()?;
        (!seen.insert(key)).then_some(key)
    })
}

/// How a metric operation judges the filter list a request carries, or `None` for a list it can
/// filter by: the repeated key first, then the list's own modelled bound, so a caller that
/// repeated a key is told to de-duplicate rather than to shorten.
pub fn filters_refusal(filters: &[FilterV2]) -> Option<InvalidRequestException> {
    if let Some(repeated) = duplicate_filter_key(filters) {
        return Some(duplicate_filter(repeated));
    }
    (!(FILTERS_V2_MINIMUM..=FILTERS_V2_MAXIMUM).contains(&filters.len()))
        .then(invalid_filter_list)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of a refusal, whichever of the two classes it is.
    fn sentence(refusal: Option<MetricRequestRefusal>) -> Option<String> {
        match refusal {
            Some(MetricRequestRefusal::Request(held)) => held.message,
            Some(MetricRequestRefusal::Parameter(held)) => held.message,
            None => None,
        }
    }

    /// A grouping list inside the bound is accepted, a longer one is the limit's own sentence,
    /// and a value the model's set does not carry is the body this service could not read.
    #[test]
    fn the_grouping_rule_spans_the_bound_and_the_value_set() {
        let valid: Vec<String> = GROUPING_VALUES
            .iter()
            .take(GROUPINGS_MAXIMUM)
            .map(|value| (*value).to_string())
            .collect();
        assert!(
            groupings_refusal(Some(&valid)).is_none(),
            "case a list at the bound: expected no refusal, got {:?}",
            groupings_refusal(Some(&valid))
        );
        assert!(
            groupings_refusal(None).is_none(),
            "case no grouping list: expected no refusal"
        );

        let mut over: Vec<String> = valid.clone();
        over.push(GROUPING_VALUES[GROUPINGS_MAXIMUM].to_string());
        let message = sentence(groupings_refusal(Some(&over)));
        assert_eq!(
            message.as_deref(),
            Some("You can specify a maximum of 2 groupings."),
            "case one past the bound: got {message:?}"
        );
        assert!(
            matches!(
                groupings_refusal(Some(&over)),
                Some(MetricRequestRefusal::Parameter(_))
            ),
            "case one past the bound: expected the parameter class"
        );

        let unknown = vec!["NOT_A_GROUPING".to_string()];
        let message = sentence(groupings_refusal(Some(&unknown)));
        assert_eq!(
            message.as_deref(),
            Some(super::super::INVALID_REQUEST_BODY_MESSAGE),
            "case a value the set does not carry: got {message:?}"
        );
        assert!(
            matches!(
                groupings_refusal(Some(&unknown)),
                Some(MetricRequestRefusal::Request(_))
            ),
            "case a value the set does not carry: expected the request class"
        );
    }

    /// The repeated key is the one the sentence names, and it is reported ahead of the list's
    /// own bound.
    #[test]
    fn the_filter_rule_names_the_repeated_key_before_the_bound() {
        let filter = |key: &str| FilterV2 {
            filter_key: Some(key.to_string()),
            ..FilterV2::default()
        };
        let distinct: Vec<FilterV2> = ["QUEUE", "CHANNEL"].iter().map(|key| filter(key)).collect();
        assert!(
            filters_refusal(&distinct).is_none(),
            "case distinct keys: expected no refusal"
        );

        // Past the bound AND repeating a key: the repetition is what is reported.
        let repeated: Vec<FilterV2> = [
            "QUEUE",
            "CHANNEL",
            "AGENT",
            "ROUTING_PROFILE",
            "QUEUE",
            "AGENT_HIERARCHY_LEVEL_ONE",
        ]
        .iter()
        .map(|key| filter(key))
        .collect();
        let message = filters_refusal(&repeated).and_then(|refusal| refusal.message);
        assert_eq!(
            message.as_deref(),
            Some("Invalid request with duplicate filter: QUEUE"),
            "case a repeated key past the bound: got {message:?}"
        );

        let too_many: Vec<FilterV2> = [
            "QUEUE",
            "CHANNEL",
            "AGENT",
            "ROUTING_PROFILE",
            "AGENT_HIERARCHY_LEVEL_ONE",
            "AGENT_HIERARCHY_LEVEL_TWO",
        ]
        .iter()
        .map(|key| filter(key))
        .collect();
        let message = filters_refusal(&too_many).and_then(|refusal| refusal.message);
        assert_eq!(
            message.as_deref(),
            Some(INVALID_FILTER_LIST_MESSAGE),
            "case distinct keys past the bound: got {message:?}"
        );

        let none: Vec<FilterV2> = Vec::new();
        let message = filters_refusal(&none).and_then(|refusal| refusal.message);
        assert_eq!(
            message.as_deref(),
            Some(INVALID_FILTER_LIST_MESSAGE),
            "case no filter at all: got {message:?}"
        );
    }

    /// The v2 endpoint's grouping limit is its own sentence, at its own larger bound.
    #[test]
    fn the_v2_grouping_limit_is_its_own_sentence() {
        let list = |count: usize| -> Vec<String> {
            (0..count).map(|slot| format!("GROUPING_{slot}")).collect()
        };
        for count in 0..=GROUPINGS_V2_MAXIMUM {
            let groupings = list(count);
            assert!(
                groupings_v2_refusal(Some(&groupings)).is_none(),
                "case {count} groupings: expected no refusal, got {:?}",
                groupings_v2_refusal(Some(&groupings))
            );
        }
        let over = list(GROUPINGS_V2_MAXIMUM + 1);
        let message = groupings_v2_refusal(Some(&over)).and_then(|refusal| refusal.message);
        assert_eq!(
            message.as_deref(),
            Some(TOO_MANY_GROUPINGS_V2_MESSAGE),
            "case one past the v2 bound: got {message:?}"
        );
        assert_ne!(
            TOO_MANY_GROUPINGS_V2_MESSAGE,
            too_many_groupings().message.unwrap_or_default(),
            "the two endpoints state different sentences for their own limits"
        );
    }
}
