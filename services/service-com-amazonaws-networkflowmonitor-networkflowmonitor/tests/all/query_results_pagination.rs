// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the CONTINUATION TOKEN of the Network Flow Monitor reads
//! whose whole answer is computed in a single page — the four `GetQueryResults*`
//! families and `GetMonitorScopeSuggestions` — driven over the service's own
//! `restJson1` wire protocol through the same `MultiServiceRouter` the production
//! emulator dispatches with.
//!
//! The rule pinned here: a `@paginated` read that issues no `nextToken` on any page
//! resolves a token no page of its answer issued to the END of that answer — HTTP
//! 200 with an empty `items` member and no token carried onward — rather than
//! refusing it, because the token is an unconstrained optional `String`
//! (`smithy_query(query="operation",
//! operation="GetQueryResultsWorkloadInsightsTopContributors")`: `nextToken`
//! `{target: String, httpQuery: "nextToken"}`, no `@pattern` and no `@length`) that
//! the model states no validity rule for. So a pagination loop that hands back a
//! stale, replayed or foreign cursor reads its final empty page and stops.
//!
//! The boundary of that rule is pinned too: the LISTINGS of this service mint their
//! own tagged cursors and can place a token in a sequence of several pages, so one
//! they never issued is still refused there.
//!
//! Every test asserts the rule over a SET of tokens crossed with every reader of
//! the class; the token the issue recorded is one row.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::harness::{extra_region, recent_window, targets, Answer, Emulator};

/// How long a poll for a status the clock owes keeps looking before it gives up.
/// Deliberately far longer than the span a fresh resource or query settles after,
/// so a loaded host does not decide the outcome.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);

/// How long one round of such a poll waits before looking again.
const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// One read of the class: a `@paginated` operation whose whole answer this
/// emulator computes in a single page, so no page of it ever issues a `nextToken`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reader {
    /// `GET /monitors/{monitorName}/topContributorsQueries/{queryId}/results`.
    MonitorTopContributors,
    /// `GET /workloadInsights/{scopeId}/topContributorsQueries/{queryId}/results`.
    WorkloadInsights,
    /// `GET /workloadInsights/{scopeId}/topContributorsDataQueries/{queryId}/results`.
    WorkloadInsightsData,
    /// `GET /performance-monitors/{monitorName}/queries/{queryId}/results`.
    PerformanceMonitor,
    /// `GET /monitor-scope-suggestions?monitorArn=..`.
    ScopeSuggestions,
}

/// Every reader of the class, so a table spans it rather than the one operation the
/// issue recorded.
const READERS: &[Reader] = &[
    Reader::MonitorTopContributors,
    Reader::WorkloadInsights,
    Reader::WorkloadInsightsData,
    Reader::PerformanceMonitor,
    Reader::ScopeSuggestions,
];

impl Reader {
    /// The member the operation's `@paginated` trait names as its `items`, read off
    /// `smithy_query(query="operation", operation="<this operation>")`.
    fn items(self) -> &'static str {
        match self {
            Reader::MonitorTopContributors | Reader::WorkloadInsights => "topContributors",
            Reader::WorkloadInsightsData => "datapoints",
            Reader::PerformanceMonitor => "data",
            Reader::ScopeSuggestions => "accountsToAdd",
        }
    }
}

/// A read of one reader, with everything but the `nextToken` already in its URI.
struct Target {
    reader: Reader,
    /// The URI, already carrying any `@httpQuery` member the operation requires.
    uri: String,
}

impl Target {
    /// The same read with `token` appended as the `nextToken` query member, or
    /// without one when `token` is `None`.
    fn with_token(&self, token: Option<&str>) -> String {
        let Some(token) = token else {
            return self.uri.clone();
        };
        let separator = if self.uri.contains('?') { '&' } else { '?' };
        format!("{}{separator}nextToken={token}", self.uri)
    }
}

/// One emulator holding a scope, a monitor, a performance monitor and one settled
/// query per family: the state every reader of the class answers from.
struct Plane {
    emulator: Emulator,
    targets: Vec<Target>,
    /// A cursor `ListScopes` really issued, so the table can hand a results reader a
    /// token this service DID mint — for another listing.
    issued_listing_cursor: String,
}

impl Plane {
    async fn new() -> Self {
        let emulator = Emulator::new();

        let scope = emulator
            .create_scope(json!({ "targets": targets(&[("123456789012", "us-east-1")]) }))
            .await;
        assert_eq!(
            scope.status, 200,
            "the parent scope must be created, got {} with body {}",
            scope.status, scope.body
        );
        let scope_id = scope.text("scopeId");
        let scope_arn = scope.text("scopeArn");

        // A second scope, in its own Region (one scope per account and Region), so
        // `ListScopes` has more than one page and issues a real cursor.
        let second = emulator
            .create_scope_in(
                extra_region(0),
                json!({ "targets": targets(&[("210987654321", "us-east-2")]) }),
            )
            .await;
        assert_eq!(
            second.status, 200,
            "the second scope must be created, got {} with body {}",
            second.status, second.body
        );
        let first_page = emulator.list_scopes("?maxResults=1").await;
        let issued_listing_cursor = first_page.text("nextToken");
        assert!(
            !issued_listing_cursor.is_empty(),
            "a listing of two scopes capped at one must issue a cursor, got body {}",
            first_page.body
        );

        let monitor_name = "token-plane-monitor";
        let monitor = emulator
            .create_monitor(json!({
                "monitorName": monitor_name,
                "scopeArn": scope_arn,
                "localResources": [{ "type": "AWS::EC2::VPC", "identifier": "vpc-0123456789abcdef0" }],
            }))
            .await;
        assert_eq!(
            monitor.status, 200,
            "the parent monitor must be created, got {} with body {}",
            monitor.status, monitor.body
        );
        let monitor_arn = monitor.text("monitorArn");

        let performance_name = "token-plane-performance";
        let performance = emulator
            .create_performance_monitor(json!({
                "monitorName": performance_name,
                "targets": [{
                    "type": "AWS::EC2::VPC",
                    "identifier": format!("arn:aws:ec2:us-west-2:123456789012:vpc/vpc-{:017x}", 1),
                }],
            }))
            .await;
        assert_eq!(
            performance.status, 201,
            "the performance monitor must be created, got {} with body {}",
            performance.status, performance.body
        );

        // The monitor's coverage is determined once it is up, so the suggestions
        // read answers one settled body rather than a status still moving.
        await_condition(
            || emulator.get_monitor(monitor_name),
            |read| read.text("monitorStatus") == "ACTIVE",
            "the monitor reaching ACTIVE",
        )
        .await;

        // A window inside the look-back a `startTime` is bounded by, so every start
        // below is accepted and the rows are about the PAGING of its results.
        let (start, end) = recent_window();
        let window = json!({
            "startTime": start,
            "endTime": end,
        });
        let mut targets_built: Vec<Target> = Vec::new();
        for reader in READERS {
            let uri = match reader {
                Reader::ScopeSuggestions => {
                    format!("/monitor-scope-suggestions?monitorArn={}", encoded(&monitor_arn))
                }
                Reader::PerformanceMonitor => {
                    let collection = format!("/performance-monitors/{performance_name}/queries");
                    let mut body = window.clone();
                    body["queryType"] = json!("TOP_PATHS");
                    let query_id = start_and_settle(&emulator, &collection, body, *reader).await;
                    format!("{collection}/{query_id}/results")
                }
                _ => {
                    let collection = match reader {
                        Reader::MonitorTopContributors => {
                            format!("/monitors/{monitor_name}/topContributorsQueries")
                        }
                        Reader::WorkloadInsights => {
                            format!("/workloadInsights/{scope_id}/topContributorsQueries")
                        }
                        _ => format!("/workloadInsights/{scope_id}/topContributorsDataQueries"),
                    };
                    let mut body = window.clone();
                    // A metric the family's own enum declares: `MonitorMetric` for
                    // the monitor family, `WorkloadInsightsMetric` for the other
                    // two — deliberately not the one the issue recorded.
                    body["metricName"] = match reader {
                        Reader::MonitorTopContributors => json!("ROUND_TRIP_TIME"),
                        _ => json!("RETRANSMISSIONS"),
                    };
                    body["destinationCategory"] = json!("UNCLASSIFIED");
                    let query_id = start_and_settle(&emulator, &collection, body, *reader).await;
                    format!("{collection}/{query_id}/results")
                }
            };
            targets_built.push(Target {
                reader: *reader,
                uri,
            });
        }

        Self {
            emulator,
            targets: targets_built,
            issued_listing_cursor,
        }
    }

    async fn read(&self, target: &Target, token: Option<&str>) -> Answer {
        self.emulator
            .call("GET", &target.with_token(token), None)
            .await
    }
}

/// A query-string value with every character outside the unreserved set
/// percent-encoded, as an SDK puts one on the wire.
fn encoded(value: &str) -> String {
    value
        .chars()
        .map(|c| match c {
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '.' | '_' | '~' => c.to_string(),
            other => format!("%{:02X}", other as u32),
        })
        .collect()
}

/// Look again until `holds` is true of the answer `call` gives, or the deadline
/// passes: a test waits for the CONDITION, never for a span of the clock. Answers
/// the settled read.
async fn await_condition<C, F, P>(mut call: C, holds: P, what: &str) -> Answer
where
    C: FnMut() -> F,
    F: std::future::Future<Output = Answer>,
    P: Fn(&Answer) -> bool,
{
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let read = call().await;
        if holds(&read) {
            return read;
        }
        assert!(
            Instant::now() < deadline,
            "case {what:?}: the condition never held; last answer {} with body {}",
            read.status,
            read.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Start one query under `collection` and poll until it reports `SUCCEEDED`, which
/// is when its results are reported at all. Answers the minted `queryId`.
async fn start_and_settle(
    emulator: &Emulator,
    collection: &str,
    body: Value,
    reader: Reader,
) -> String {
    let started = emulator.call("POST", collection, Some(body)).await;
    assert_eq!(
        started.status, 200,
        "case {reader:?}: the query must start, got {} with body {}",
        started.status, started.body
    );
    let query_id = started.text("queryId");
    assert!(
        !query_id.is_empty(),
        "case {reader:?}: the start must mint a query id, got body {}",
        started.body
    );
    let status_uri = format!("{collection}/{query_id}/status");
    await_condition(
        || emulator.call("GET", &status_uri, None),
        |read| read.text("status") == "SUCCEEDED",
        &format!("{reader:?} reaching SUCCEEDED"),
    )
    .await;
    query_id
}

/// One token a request can carry, and what it varies.
struct TokenRow {
    case: &'static str,
    token: String,
}

/// Tokens no page of a single-page answer ever issued, spanning the dimensions the
/// rule generalises over: length (empty, short, 512 characters), character set
/// (words, punctuation, hex, percent-encoded bytes), form (a UUID, a base64-looking
/// string) and PROVENANCE (a cursor another listing of this very service really
/// issued).
fn unissued_tokens(issued_listing_cursor: &str) -> Vec<TokenRow> {
    vec![
        TokenRow {
            case: "an empty token value",
            token: String::new(),
        },
        TokenRow {
            case: "the token the issue recorded",
            token: "sim2real-page-token-never-issued".to_string(),
        },
        TokenRow {
            case: "a four-character word",
            token: "abcd".to_string(),
        },
        TokenRow {
            case: "punctuation an opaque cursor may carry",
            token: "page.token-1_2~3".to_string(),
        },
        TokenRow {
            case: "a base64-looking cursor with its padding encoded",
            token: format!("eyJwYWdlIjoyfQ{}", encoded("==")),
        },
        TokenRow {
            case: "hex, the encoding this service's own listings use",
            token: "6e6f742d612d7265616c2d637572736f72".to_string(),
        },
        TokenRow {
            case: "a UUID-shaped token, the form this service mints ids in",
            token: "3f2504e0-4f89-41d3-9a0c-0305e82c3301".to_string(),
        },
        TokenRow {
            case: "512 characters, far past any cursor this service mints",
            token: "a".repeat(512),
        },
        TokenRow {
            case: "a cursor ListScopes really issued, handed to another read",
            token: issued_listing_cursor.to_string(),
        },
    ]
}

#[tokio::test]
async fn a_single_page_read_answers_an_unissued_token_with_its_empty_last_page() {
    let plane = Plane::new().await;

    for target in &plane.targets {
        let reader = target.reader;
        // The first page, which is also the last: the baseline every token row is
        // compared against.
        let first = plane.read(target, None).await;
        assert_eq!(
            first.status, 200,
            "case {reader:?}/no token: expected 200, got {} with body {}",
            first.status, first.body
        );
        assert_eq!(
            first.member(reader.items()),
            &json!([]),
            "case {reader:?}/no token: expected an empty result page, got {:?}",
            first.member(reader.items())
        );
        assert_eq!(
            first.member("nextToken"),
            &Value::Null,
            "case {reader:?}/no token: a single page issues no resume token, got {:?}",
            first.member("nextToken")
        );

        for row in unissued_tokens(&plane.issued_listing_cursor) {
            let case = format!("{reader:?}/{}", row.case);
            let answer = plane.read(target, Some(&row.token)).await;
            assert_eq!(
                answer.status, 200,
                "case {case:?}: a token this answer never issued reads the empty last page, \
                 got {} with body {}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.member(reader.items()),
                &json!([]),
                "case {case:?}: expected no items past the end of the answer, got {:?}",
                answer.member(reader.items())
            );
            assert_eq!(
                answer.member("nextToken"),
                &Value::Null,
                "case {case:?}: the terminal page carries no token onward, got {:?}",
                answer.member("nextToken")
            );
            assert_eq!(
                answer.body, first.body,
                "case {case:?}: the unissued token reads the SAME last page as the \
                 token-less read, got {} instead of {}",
                answer.body, first.body
            );
            // The read changes nothing a later reader sees.
            let again = plane.read(target, Some(&row.token)).await;
            assert_eq!(
                again.body, answer.body,
                "case {case:?}: two reads answer one body, got {} then {}",
                answer.body, again.body
            );
        }
    }
}

#[tokio::test]
async fn a_page_size_beside_an_unissued_token_still_reads_the_empty_last_page() {
    let plane = Plane::new().await;

    // `maxResults` is bounded 1..25 on `GetMonitorScopeSuggestions`, 1..500 on
    // `GetQueryResultsPerformanceMonitor` and unconstrained (`Integer`) on the three
    // top-contributors families (`smithy_query(query="operation", operation="…")`),
    // so 1 and 25 are inside every one of those ranges.
    for page_size in [1, 25] {
        for target in &plane.targets {
            let reader = target.reader;
            let separator = if target.uri.contains('?') { '&' } else { '?' };
            let uri = format!(
                "{}{separator}maxResults={page_size}&nextToken=abcd",
                target.uri
            );
            let answer = plane.emulator.call("GET", &uri, None).await;
            let case = format!("{reader:?}/maxResults={page_size} with an unissued token");
            assert_eq!(
                answer.status, 200,
                "case {case:?}: expected 200, got {} with body {}",
                answer.status, answer.body
            );
            assert_eq!(
                answer.member(reader.items()),
                &json!([]),
                "case {case:?}: expected no items past the end of the answer, got {:?}",
                answer.member(reader.items())
            );
            assert_eq!(
                answer.member("nextToken"),
                &Value::Null,
                "case {case:?}: the terminal page carries no token onward, got {:?}",
                answer.member("nextToken")
            );
        }
    }
}

#[tokio::test]
async fn a_listing_that_mints_its_own_cursors_still_refuses_one_it_never_issued() {
    // The boundary of the rule: a listing walks several pages and mints a tagged
    // cursor for each, so it CAN place a token in its own sequence — one it never
    // issued is refused there rather than served as a page.
    let plane = Plane::new().await;

    for (case, query) in [
        ("a word no listing issued", "?nextToken=abcd"),
        (
            "a cursor shaped like this service's hex tokens",
            "?nextToken=6e6f742d612d7265616c2d637572736f72",
        ),
    ] {
        let answer = plane.emulator.list_scopes(query).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: a listing refuses a cursor it never issued, got {} with body {}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.class(),
            "ValidationException",
            "case {case:?}: expected ValidationException, got {:?} with body {}",
            answer.class(),
            answer.body
        );
    }

    // And a cursor it DID issue resumes the walk it belongs to.
    let resumed = plane
        .emulator
        .list_scopes(&format!(
            "?maxResults=1&nextToken={}",
            plane.issued_listing_cursor
        ))
        .await;
    assert_eq!(
        resumed.status, 200,
        "a cursor this listing issued resumes it, got {} with body {}",
        resumed.status, resumed.body
    );
    assert_eq!(
        resumed.member("scopes").as_array().map(Vec::len),
        Some(1),
        "the resumed page carries the one scope left, got {:?}",
        resumed.member("scopes")
    );
}
