// SPDX-License-Identifier: CC0-1.0

//! When a listing of the session store hands back a `nextToken`, asserted over every
//! listing that pages that store: `ListSessions`, `ListInvocations` and
//! `ListInvocationSteps`.
//!
//! THE RULE UNDER TEST: the cursor records where the PAGE SIZE stopped the page, not
//! whether another item remains — so a page filled to the page size in force carries a
//! `nextToken` whether or not anything sits behind it, and only a SHORT page (the empty
//! one included) carries none, which is what ends a walk. The table's rows differ along
//! what the rule generalises over: the listing, the stored item count against the page
//! size (fewer, exactly as many, more), and how the page size was set (absent, so the
//! modelled default, and each published bound of `maxResults`).
//!
//! Every test drives real HTTP requests through the framework router over the shared
//! engine, reusing the request harness of `tests/all/sessions.rs` rather than a second
//! copy of it, so the wire protocol (restJson1), the URI bindings, the boundary validator
//! and the handler are all exercised and every assertion reads a response BODY.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::sessions::{call, create_invocation, create_session, label, put_step, router};

/// The page size a listing serves a request that names no `maxResults`: the default the
/// model declares for the member
/// (`smithy_query(query="operation",operation="ListSessions,ListInvocations,ListInvocationSteps")`
/// -> `maxResults` has `default: 10` in all three).
const MODELLED_DEFAULT: usize = 10;

/// The published bounds of `maxResults`, from the same query: `range {min: 1, max: 1000}`.
const MIN_MAX_RESULTS: i64 = 1;

/// See [`MIN_MAX_RESULTS`].
const MAX_MAX_RESULTS: i64 = 1000;

/// The instant the first seeded step carries; each later one is a second after it.
const STEP_TIME: i64 = 1_783_501_811;

/// One of the listings that pages the session store.
#[derive(Clone, Copy, Debug)]
enum Listing {
    Sessions,
    Invocations,
    InvocationSteps,
}

/// The scope the seeded items live in: the session they belong to, and the invocation the
/// steps were written under.
struct Scope {
    session_id: String,
    invocation_id: String,
}

impl Listing {
    /// The output member the page's items travel in.
    fn items_member(self) -> &'static str {
        match self {
            Self::Sessions => "sessionSummaries",
            Self::Invocations => "invocationSummaries",
            Self::InvocationSteps => "invocationStepSummaries",
        }
    }

    /// The member of one summary that identifies the item it reports.
    fn id_member(self) -> &'static str {
        match self {
            Self::Sessions => "sessionId",
            Self::Invocations => "invocationId",
            Self::InvocationSteps => "invocationStepId",
        }
    }

    /// The URI this listing is addressed at, carrying `query`.
    fn path(self, scope: &Scope, query: &str) -> String {
        let session = label(&scope.session_id);
        match self {
            Self::Sessions => format!("/sessions/{query}"),
            Self::Invocations => format!("/sessions/{session}/invocations/{query}"),
            Self::InvocationSteps => format!("/sessions/{session}/invocationSteps/{query}"),
        }
    }

    /// The request body this listing takes: the step listing narrows to one invocation, so
    /// a seeded session's steps are listed whatever else the store holds.
    fn body(self, scope: &Scope) -> Value {
        match self {
            Self::Sessions => Value::Null,
            Self::Invocations => json!({}),
            Self::InvocationSteps => json!({ "invocationIdentifier": scope.invocation_id }),
        }
    }

    /// Store `total` items this listing reports — and nothing else it would report —
    /// answering the scope they live in and their ids in store order.
    async fn seed(self, router: &MultiServiceRouter, total: usize) -> (Scope, Vec<String>) {
        let mut stored: Vec<String> = Vec::with_capacity(total);
        let scope = match self {
            Self::Sessions => {
                // The account-wide listing reports every session the store holds, so the
                // only sessions created are the items the row describes.
                for n in 0..total {
                    let (session_id, _) =
                        create_session(router, json!({ "n": n.to_string() })).await;
                    stored.push(session_id);
                }
                Scope {
                    session_id: String::new(),
                    invocation_id: String::new(),
                }
            }
            Self::Invocations => {
                let (session_id, _) = create_session(router, json!({ "n": "0" })).await;
                for n in 0..total {
                    stored.push(
                        create_invocation(
                            router,
                            &session_id,
                            json!({ "description": format!("invocation-{n}") }),
                        )
                        .await,
                    );
                }
                Scope {
                    session_id,
                    invocation_id: String::new(),
                }
            }
            Self::InvocationSteps => {
                let (session_id, _) = create_session(router, json!({ "n": "0" })).await;
                let invocation_id = create_invocation(router, &session_id, json!({})).await;
                for n in 0..total {
                    stored.push(
                        put_step(
                            router,
                            &session_id,
                            &invocation_id,
                            STEP_TIME + n as i64,
                            &json!({ "contentBlocks": [{ "text": format!("step-{n}") }] }),
                        )
                        .await,
                    );
                }
                Scope {
                    session_id,
                    invocation_id,
                }
            }
        };
        assert_eq!(
            stored.len(),
            total,
            "{self:?}: seeding {total} items stored {stored:?}"
        );
        (scope, stored)
    }
}

/// Read one page of `listing`, with the page size and cursor the caller asks for.
async fn page(
    router: &MultiServiceRouter,
    listing: Listing,
    scope: &Scope,
    max_results: Option<i64>,
    token: Option<&str>,
) -> (u16, Value) {
    let mut query = String::new();
    let mut separator = '?';
    if let Some(value) = max_results {
        query.push_str(&format!("{separator}maxResults={value}"));
        separator = '&';
    }
    if let Some(cursor) = token {
        query.push_str(&format!("{separator}nextToken={cursor}"));
    }
    call(
        router,
        "POST",
        &listing.path(scope, &query),
        listing.body(scope),
    )
    .await
}

/// The ids a page reports, in the order it reports them.
fn ids(case: &str, listing: Listing, body: &Value) -> Vec<String> {
    body[listing.items_member()]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: {listing:?} must report {}, got {body:?}",
                listing.items_member()
            )
        })
        .iter()
        .map(|summary| {
            summary[listing.id_member()]
                .as_str()
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: {listing:?} summary must carry {}, got {summary:?}",
                        listing.id_member()
                    )
                })
                .to_string()
        })
        .collect()
}

/// The cursor a page carries, or `None` when it carries none.
fn cursor(body: &Value) -> Option<String> {
    body.get("nextToken")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// One row of the table: how many items the listing's scope holds, the `maxResults` the
/// request names, and the page size that is then in force.
struct Row {
    case: &'static str,
    stored: usize,
    max_results: Option<i64>,
    limit: usize,
}

/// The rows every test below walks.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an empty scope at the published minimum page size",
            stored: 0,
            max_results: Some(MIN_MAX_RESULTS),
            limit: MIN_MAX_RESULTS as usize,
        },
        Row {
            case: "one item, one per page: the page size bounds it exactly",
            stored: 1,
            max_results: Some(MIN_MAX_RESULTS),
            limit: MIN_MAX_RESULTS as usize,
        },
        Row {
            case: "as many items as the page holds",
            stored: 2,
            max_results: Some(2),
            limit: 2,
        },
        Row {
            case: "more items than the page holds",
            stored: 3,
            max_results: Some(2),
            limit: 2,
        },
        Row {
            case: "fewer items than the page holds",
            stored: 2,
            max_results: Some(3),
            limit: 3,
        },
        Row {
            case: "no maxResults at all, fewer items than the modelled default",
            stored: 2,
            max_results: None,
            limit: MODELLED_DEFAULT,
        },
        Row {
            case: "the published maximum page size",
            stored: 2,
            max_results: Some(MAX_MAX_RESULTS),
            limit: MAX_MAX_RESULTS as usize,
        },
    ]
}

/// Every listing of the session store.
const LISTINGS: [Listing; 3] = [
    Listing::Sessions,
    Listing::Invocations,
    Listing::InvocationSteps,
];

/// RULE: a page carries a `nextToken` exactly when the page size bounded it — when it
/// reports as many items as the page size in force — and a short page carries none.
#[tokio::test]
async fn a_cursor_is_due_exactly_when_the_page_size_bounded_the_page() {
    for listing in LISTINGS {
        for row in rows() {
            let case = format!("{listing:?}: {}", row.case);
            let router = router();
            let (scope, stored) = listing.seed(&router, row.stored).await;

            let (status, body) = page(&router, listing, &scope, row.max_results, None).await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected 200, got {status} {body:?}"
            );
            let reported = ids(&case, listing, &body);
            let due = row.stored.min(row.limit);
            assert_eq!(
                reported.len(),
                due,
                "case {case:?}: expected a page of {due}, got {reported:?}"
            );
            let expects_cursor = reported.len() == row.limit;
            assert_eq!(
                cursor(&body).is_some(),
                expects_cursor,
                "case {case:?}: a cursor is due iff the page size bounded the page \
                 ({expects_cursor}), got {body:?}"
            );
            assert_eq!(
                reported,
                stored[..due].to_vec(),
                "case {case:?}: the page must report the stored items in store order, got \
                 {reported:?}"
            );
        }
    }
}

/// RULE: the cursor a bounded page hands back resumes the listing strictly after that
/// page, and the walk ends on the first page the page size did not bound — so the pages
/// concatenate to every stored item exactly once however the page size was set.
#[tokio::test]
async fn a_walk_resumes_on_the_cursor_and_ends_on_an_unbounded_page() {
    for listing in LISTINGS {
        for row in rows() {
            let case = format!("{listing:?}: {}", row.case);
            let router = router();
            let (scope, stored) = listing.seed(&router, row.stored).await;

            let mut seen: Vec<String> = Vec::new();
            let mut page_sizes: Vec<usize> = Vec::new();
            let mut token: Option<String> = None;
            loop {
                let (status, body) =
                    page(&router, listing, &scope, row.max_results, token.as_deref()).await;
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected 200, got {status} {body:?}"
                );
                let reported = ids(&case, listing, &body);
                page_sizes.push(reported.len());
                seen.extend(reported);
                token = cursor(&body);
                let Some(ref cursor) = token else {
                    break;
                };
                assert!(
                    page_sizes.last().copied() == Some(row.limit),
                    "case {case:?}: only a page the page size bounded may carry a cursor, got \
                     pages {page_sizes:?} and cursor {cursor:?}"
                );
                // The walk cannot outrun the store: every page but the last is full, so
                // the stored count bounds how many there can be.
                assert!(
                    page_sizes.len() <= row.stored + 1,
                    "case {case:?}: the walk did not terminate, got pages {page_sizes:?}"
                );
            }

            assert_eq!(
                seen, stored,
                "case {case:?}: the pages must concatenate to every stored item once, in store \
                 order; got {seen:?} over pages {page_sizes:?}"
            );
            assert!(
                page_sizes.last().copied().is_some_and(|last| last < row.limit),
                "case {case:?}: a walk ends on a page the page size did not bound, got pages \
                 {page_sizes:?}"
            );
        }
    }
}
