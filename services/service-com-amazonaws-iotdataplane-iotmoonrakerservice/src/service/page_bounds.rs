// SPDX-License-Identifier: CC0-1.0

//! The PAGE a listing is asked for, where the largest page the service answers is a ceiling
//! on the PAGE rather than a bound on the REQUEST.
//!
//! # The rule
//!
//! A listing of this plane weighs the page size it is asked for and refuses one it will not
//! page by as the malformed request it is, in that operation's own sentence
//! ([`crate::service::input_validation`]). The named-shadow listing is the one whose UPPER
//! bound is not such a refusal: asked for a bigger page than it answers, it answers the
//! biggest page it has ([`CAPPED_PAGE_SIZES`]) rather than refusing the call, so a caller that
//! asks for more names than the listing pages by is served. Its FLOOR is still the request's
//! — a page size below it asks for no page at all — and so is a value the member's modelled
//! type cannot read, which is no page size in any form.
//!
//! # Why a seam in front of the walk
//!
//! The framework's centralized walk is deserialize -> validate -> handle, and the validate
//! step enforces every bound the model declares before a handler runs, so no handler can
//! serve a request the model's own bound has already refused. The one seam that runs AHEAD of
//! that walk is the operation [`crate::service::EmulatedService::override_operation`] hands
//! back, which is handed the request: the page the request asks for is read there and
//! rewritten to the page the listing answers, so the whole walk — every other bound, every
//! handler's answer and every modelled status — stays the framework's, and the handler pages
//! by a size it would have clamped anyway.
//!
//! Nothing else about the request changes: the path, the method, the headers, the body and
//! every other query pair are carried over byte for byte, and `ctx` still reports the request
//! as the client sent it.

use ::aws_smithy_runtime_api::http::Request as RtRequest;

/// The listings whose largest page is a ceiling on the page rather than a bound on the
/// request: the operation, the member its page size is bound to, and the biggest page it
/// answers.
///
/// Source: `smithy_query(query="operation", operation="ListNamedShadowsForThing")` —
/// `pageSize` is bound to the query, targets a modelled `integer` and carries
/// `range {min: 1, max: 100}`, whose maximum is the largest page the listing answers and the
/// page it answers a request that asks for none ([`crate::state::DEFAULT_SHADOW_PAGE_SIZE`]).
/// The other two listings of this plane are deliberately absent: each refuses a `maxResults`
/// above its own modelled maximum, in its own sentence.
const CAPPED_PAGE_SIZES: &[CappedPageSize] = &[CappedPageSize {
    operation: "ListNamedShadowsForThing",
    member: "pageSize",
    largest_page: crate::state::DEFAULT_SHADOW_PAGE_SIZE,
}];

/// One listing's page ceiling.
struct CappedPageSize {
    /// The operation the request was routed to, as the routing table names it.
    operation: &'static str,
    /// The query parameter the page size is bound to.
    member: &'static str,
    /// The biggest page that listing answers, which is what a request asking for more is
    /// served.
    largest_page: usize,
}

/// `req` with the page it asks for capped at the largest page the served operation answers,
/// or `None` where there is nothing to cap, which is every other request.
///
/// `None` covers: an operation whose page size is a bound on the request, a request that binds
/// no page size, a request whose page size the member's modelled type cannot read (no page
/// size at all, which the front door refuses in the member's own sentence), a page the listing
/// answers as it stands, and a request this emulator cannot rebuild.
#[must_use]
pub fn capped_page_size(operation: &str, req: &RtRequest) -> Option<RtRequest> {
    let capped = CAPPED_PAGE_SIZES
        .iter()
        .find(|capped| capped.operation == operation)?;
    let (path, query) = req.uri().split_once('?')?;
    let asked = ::service_common::bound_query_parameter(query, capped.member)?;
    // Read exactly as wide as the Smithy `integer` the request is deserialized into: text
    // that is no value of that type is no page size, and stays the front door's refusal.
    let asked = asked.parse::<i32>().ok()?;
    let largest = i32::try_from(capped.largest_page).unwrap_or(i32::MAX);
    if asked <= largest {
        return None;
    }
    let served = rewritten_query(query, capped.member, largest);
    let Some(mut capped_request) = req.try_clone() else {
        // A body this request cannot replay cannot be carried into a rewritten one, so the
        // request is served exactly as it arrived — which is the front door's refusal of the
        // page it asked for. Traced, because it is the one path where this rule is not
        // applied.
        ::tracing::warn!(
            operation,
            "a page size was left as the caller asked for it: the request cannot be rebuilt"
        );
        return None;
    };
    match capped_request.set_uri(format!("{path}?{served}")) {
        Ok(()) => Some(capped_request),
        Err(_) => {
            ::tracing::warn!(
                operation,
                "a page size was left as the caller asked for it: the rewritten URI does not \
                 parse"
            );
            None
        }
    }
}

/// `query` with every pair that binds `member` carrying `page_size` instead, and every other
/// pair byte for byte as the client wrote it.
///
/// The NAME is compared decoded, the way the protocol's own query deserializer binds a member,
/// so whichever spelling the client wrote the parameter in is the one rewritten; the value
/// written is a decimal integer, which needs no escaping.
fn rewritten_query(query: &str, member: &str, page_size: i32) -> String {
    let mut rewritten = String::with_capacity(query.len());
    for (index, pair) in query.split('&').enumerate() {
        if index > 0 {
            rewritten.push('&');
        }
        let (name, _value) = pair.split_once('=').unwrap_or((pair, ""));
        if ::smithy_server_runtime::percent_decode(name) == member {
            rewritten.push_str(name);
            rewritten.push('=');
            rewritten.push_str(&page_size.to_string());
            continue;
        }
        rewritten.push_str(pair);
    }
    rewritten
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::aws_smithy_types::body::SdkBody;

    /// The listing route, which is where a page size is bound.
    const LISTING: &str = "ListNamedShadowsForThing";

    /// A request for `uri`, as the router hands one to an operation.
    fn request(uri: &str) -> RtRequest {
        let mut req = RtRequest::new(SdkBody::empty());
        req.set_uri(uri).expect("a target the test states");
        req
    }

    /// RULE: a page size above the largest page the listing answers is rewritten to that
    /// page, and every other request is served exactly as it arrived. The rows span how far
    /// above the ceiling the value is, the bound itself, a value below it, a value the
    /// member's type cannot read, the other query pairs a request carries, a request with no
    /// page size and an operation that caps none.
    #[test]
    fn a_page_above_the_largest_the_listing_answers_is_capped_to_it() {
        let ceiling = crate::state::DEFAULT_SHADOW_PAGE_SIZE;
        // (case, operation, the target, the target served)
        let rows: Vec<(&str, &str, String, Option<String>)> = vec![
            (
                "one above the largest page",
                LISTING,
                format!("/api/things/shadow/ListNamedShadowsForThing/t?pageSize={}", ceiling + 1),
                Some("/api/things/shadow/ListNamedShadowsForThing/t?pageSize=100".to_string()),
            ),
            (
                "far above the largest page",
                LISTING,
                "/api/things/shadow/ListNamedShadowsForThing/t?pageSize=100000".to_string(),
                Some("/api/things/shadow/ListNamedShadowsForThing/t?pageSize=100".to_string()),
            ),
            (
                "the largest page itself",
                LISTING,
                format!("/api/things/shadow/ListNamedShadowsForThing/t?pageSize={ceiling}"),
                None,
            ),
            (
                "a page below it",
                LISTING,
                "/api/things/shadow/ListNamedShadowsForThing/t?pageSize=1".to_string(),
                None,
            ),
            (
                "a page size below the floor, which the front door refuses",
                LISTING,
                "/api/things/shadow/ListNamedShadowsForThing/t?pageSize=0".to_string(),
                None,
            ),
            (
                "a page size the member's type cannot read",
                LISTING,
                "/api/things/shadow/ListNamedShadowsForThing/t?pageSize=abc".to_string(),
                None,
            ),
            (
                "a page size wider than the member's type",
                LISTING,
                "/api/things/shadow/ListNamedShadowsForThing/t?pageSize=2147483648".to_string(),
                None,
            ),
            (
                "the other pairs the request carries, kept as written",
                LISTING,
                "/api/things/shadow/ListNamedShadowsForThing/t?nextToken=3&pageSize=400&x=%20"
                    .to_string(),
                Some(
                    "/api/things/shadow/ListNamedShadowsForThing/t?nextToken=3&pageSize=100&x=%20"
                        .to_string(),
                ),
            ),
            (
                "no page size at all",
                LISTING,
                "/api/things/shadow/ListNamedShadowsForThing/t?nextToken=3".to_string(),
                None,
            ),
            (
                "no query at all",
                LISTING,
                "/api/things/shadow/ListNamedShadowsForThing/t".to_string(),
                None,
            ),
            (
                "an operation whose page size is a bound on the request",
                "ListRetainedMessages",
                "/retainedMessage?maxResults=400".to_string(),
                None,
            ),
        ];

        for (case, operation, uri, expected) in rows {
            let served = capped_page_size(operation, &request(&uri));
            let served = served.map(|req| req.uri().to_string());
            assert_eq!(
                served, expected,
                "case {case:?}: expected the request served to be {expected:?}, got {served:?}"
            );
        }
    }
}
