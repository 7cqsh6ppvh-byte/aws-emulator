// SPDX-License-Identifier: CC0-1.0

//! The two LIMITS an API's own configuration puts on ONE request it executes: how deep a
//! document it runs, and how many resolvers that document may invoke.
//!
//! `GraphqlApi$queryDepthLimit` is "the maximum depth a query can have in a single request.
//! Depth refers to the amount of nested levels allowed in the body of query. The default value
//! is `0` (or unspecified), which indicates there's no depth limit … This field will produce a
//! limit error if the operation falls out of bounds", and `GraphqlApi$resolverCountLimit` is
//! "the maximum number of resolvers that can be invoked in a single request. The default value
//! is `0` (or unspecified), which will set the limit to `10000`", with the same sentence about
//! falling out of bounds.
//!
//! A limit the request fell out of is reported INSIDE the GraphQL result, as ONE typed error
//! of the OPERATION: it names no `path` of a field, because the limit is about the operation
//! rather than about any one selection, and it is reported once however many selections met
//! it. What the request DID resolve is still answered beside it — the selection that fell out
//! of bounds is never dispatched, so it is `null`, and the levels above it stand.

use super::*;

/// What the API's configuration allows one request: the nesting its document may reach, and
/// the resolvers it may invoke.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct OperationLimits {
    /// `queryDepthLimit`, as the configuration holds it: `0` is no depth limit at all.
    depth: usize,
    /// `resolverCountLimit`, as the configuration holds it, with the default it stands for
    /// already read ([`DEFAULT_RESOLVER_COUNT_LIMIT`]).
    resolvers: usize,
}

impl OperationLimits {
    /// The limits `api` configures, read off the record the control plane wrote.
    ///
    /// A negative stored value is no limit either: the model admits `0` to `75` and `0` to
    /// `10000`, so anything below the range says as little about a bound as `0` does.
    pub(super) fn of_api(api: &crate::state::GraphqlApiRecord) -> Self {
        let configured = |limit: i32| usize::try_from(limit).unwrap_or_default();
        Self {
            depth: configured(api.query_depth_limit),
            resolvers: match configured(api.resolver_count_limit) {
                0 => DEFAULT_RESOLVER_COUNT_LIMIT,
                limit => limit,
            },
        }
    }

    /// Whether a selection nested `depth` levels deep falls OUT of the depth limit, counted as
    /// [`selection_depth`] counts a selection's nesting. A configured `0` bounds nothing.
    pub(super) fn beyond_depth(&self, depth: usize) -> bool {
        self.depth > 0 && depth > self.depth
    }

    /// Whether the resolver invocation numbered `invoked` — counting the ones this request has
    /// already made — falls OUT of the resolver-count limit.
    pub(super) fn beyond_resolvers(&self, invoked: usize) -> bool {
        invoked >= self.resolvers
    }
}

/// What `resolverCountLimit` stands for where the API configures none: "the default value is
/// `0` (or unspecified), which will set the limit to `10000`".
const DEFAULT_RESOLVER_COUNT_LIMIT: usize = 10_000;

/// How deep in the document the selection at `path` sits, counted from one: the nesting a
/// query's own depth is measured in.
///
/// The elements of a LIST are not a level of the document — a path entry that is an index names
/// a position inside one field's value rather than a selection of its own — so only the
/// response keys the path names are counted.
pub(super) fn selection_depth(path: &[Json]) -> usize {
    path.iter().filter(|entry| entry.is_string()).count()
}

/// The error class and the sentence each limit is reported with, which are wholly fixed text:
/// the limit is the service's own, so nothing of the request is written into either.
pub(super) const DEPTH_LIMIT_ERROR_TYPE: &str = "QueryDepthLimitReached";
/// See [`DEPTH_LIMIT_ERROR_TYPE`].
pub(super) const DEPTH_LIMIT_MESSAGE: &str = "Query depth limit reached.";
/// See [`DEPTH_LIMIT_ERROR_TYPE`].
pub(super) const RESOLVER_LIMIT_ERROR_TYPE: &str = "ResolverExecutionLimitReached";
/// See [`DEPTH_LIMIT_ERROR_TYPE`].
pub(super) const RESOLVER_LIMIT_MESSAGE: &str = "Resolver invocation limit reached.";

/// The one error a request that fell out of a limit is reported with: the class and the
/// sentence of that limit, raised against the OPERATION rather than against a field, which is
/// what the empty `path` states.
pub(super) fn limit_error(error_type: &str, message: &str) -> Json {
    json!({
        "path": Vec::<Json>::new(),
        "errorType": error_type,
        "message": message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A configured limit bounds the request, and the value that configures NO limit bounds
    /// nothing.
    #[test]
    fn a_configured_limit_bounds_the_request_and_an_unconfigured_one_does_not() {
        /// One row: the configured pair, what is being asked about, and whether it falls out
        /// of bounds.
        struct Row {
            case: &'static str,
            limits: (i32, i32),
            depth: usize,
            invoked: usize,
            beyond_depth: bool,
            beyond_resolvers: bool,
        }
        // The rows differ along what the rule generalises over: the configured value (none,
        // one, a value inside the range, each range's published maximum) and where the
        // request sits relative to it.
        let rows: &[Row] = &[
            Row {
                case: "no limit configured at all",
                limits: (0, 0),
                depth: 32,
                invoked: 9_999,
                beyond_depth: false,
                beyond_resolvers: false,
            },
            Row {
                case: "a selection at the configured depth",
                limits: (2, 1),
                depth: 2,
                invoked: 0,
                beyond_depth: false,
                beyond_resolvers: false,
            },
            Row {
                case: "a selection one level past it",
                limits: (2, 1),
                depth: 3,
                invoked: 1,
                beyond_depth: true,
                beyond_resolvers: true,
            },
            Row {
                case: "the published maximum of each range",
                limits: (75, 10_000),
                depth: 75,
                invoked: 9_999,
                beyond_depth: false,
                beyond_resolvers: false,
            },
            Row {
                case: "one past each published maximum",
                limits: (75, 10_000),
                depth: 76,
                invoked: 10_000,
                beyond_depth: true,
                beyond_resolvers: true,
            },
            Row {
                case: "the default resolver count, one past its own bound",
                limits: (0, 0),
                depth: 1,
                invoked: 10_000,
                beyond_depth: false,
                beyond_resolvers: true,
            },
        ];
        for row in rows {
            let limits = OperationLimits {
                depth: usize::try_from(row.limits.0).unwrap_or_default(),
                resolvers: match usize::try_from(row.limits.1).unwrap_or_default() {
                    0 => DEFAULT_RESOLVER_COUNT_LIMIT,
                    limit => limit,
                },
            };
            let actual = (
                limits.beyond_depth(row.depth),
                limits.beyond_resolvers(row.invoked),
            );
            assert_eq!(
                actual,
                (row.beyond_depth, row.beyond_resolvers),
                "case {:?}: expected {:?}, got {actual:?}",
                row.case,
                (row.beyond_depth, row.beyond_resolvers)
            );
        }
    }

    /// Only the response keys of a path are a level of the document.
    #[test]
    fn the_depth_of_a_selection_counts_its_response_keys_alone() {
        for (case, path, expected) in [
            ("a root field", vec![json!("top")], 1),
            ("a member of it", vec![json!("top"), json!("nested")], 2),
            (
                "a member of an element of a list",
                vec![json!("top"), json!(0), json!("nested")],
                2,
            ),
            (
                "a member nested in two lists",
                vec![json!("top"), json!(0), json!(1), json!("leaf")],
                2,
            ),
        ] {
            let actual = selection_depth(&path);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected depth {expected}, got {actual}"
            );
        }
    }
}
