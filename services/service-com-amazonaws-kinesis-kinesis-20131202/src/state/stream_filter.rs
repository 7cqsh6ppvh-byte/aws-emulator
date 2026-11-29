// SPDX-License-Identifier: CC0-1.0

//! How many streams a listing's `StreamFilter` may name, and how a request naming more is
//! refused.
//!
//! Each listing this service filters by source stream filters by ONE stream: the channel
//! listing "can filter the results by source stream" (`ListChannels`) and the queue listing
//! uses "StreamFilter to list only the queues on a particular data stream" (`ListQueues`). The
//! `@length 1..10000` the filter lists are modelled with
//! (`smithy_query(query="shape",shape="StreamFilterList")`, and the same for
//! `QueueStreamFilterList`) is therefore not the operative ceiling — the service applies a
//! stricter runtime limit of one element on top of it. A request carrying more is refused
//! BEFORE any listing is computed, so no caller is ever handed a page cut under filter
//! semantics the service does not offer (first element only, or the union of several).
//!
//! The refusal is the modelled `ValidationException` ("The request failed validation. For
//! example, a parameter value is not valid"), which every listing that takes a filter declares,
//! and the lower end of the same member's rule — a filter carrying no element at all — is the
//! modelled minimum, refused by the request-shape constraints ahead of any handler.

/// The most elements this service serves a stream filter with.
pub const MAX_STREAM_FILTER_ELEMENTS: usize = 1;

/// How a request whose filter names more streams than that is refused. FIXED text apart from
/// the input member at fault: neither the element count nor any stream the filter named is
/// quoted back.
pub fn stream_filter_too_long_message(member: &str) -> String {
    format!("{member} must contain at most one element.")
}

/// The sentence the `member` filter a request carried is refused with, or `None` when it is one
/// this service serves: absent, or naming at most [`MAX_STREAM_FILTER_ELEMENTS`] stream.
/// Generic over the entry type, since each listing models its own filter entry.
pub fn stream_filter_refusal<Entry>(member: &str, filter: Option<&[Entry]>) -> Option<String> {
    filter
        .filter(|entries| entries.len() > MAX_STREAM_FILTER_ELEMENTS)
        .map(|_| stream_filter_too_long_message(member))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The member name both listings carry their filter in.
    const STREAM_FILTER: &str = "StreamFilter";

    #[test]
    fn only_a_filter_past_one_element_is_refused() {
        // The rows differ along how many elements the filter carries — each end of the served
        // range, one past it, and the modelled maximum — and whether a filter was carried at
        // all.
        let cases: [(&str, Option<usize>, bool); 6] = [
            ("no filter at all", None, false),
            ("the empty filter", Some(0), false),
            ("one stream", Some(1), false),
            ("one stream too many", Some(2), true),
            ("three streams", Some(3), true),
            ("the modelled maximum", Some(10_000), true),
        ];
        for (case, elements, refused) in cases {
            let filter = elements.map(|count| vec![(); count]);
            let actual = stream_filter_refusal(STREAM_FILTER, filter.as_deref());
            let expected =
                refused.then(|| "StreamFilter must contain at most one element.".to_string());
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
