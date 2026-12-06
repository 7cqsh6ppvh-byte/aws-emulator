// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the SEARCH a `logGroupNamePattern` selects log groups with, over the
//! reads that take one.
//!
//! Every case drives the service the way a client does — `POST /` with
//! `X-Amz-Target: Logs_20140328.<Operation>` through the router that mounts it — so a response
//! that is not computed from the shared store cannot pass.
//!
//! The rule under test: a log-group name pattern is a REGULAR EXPRESSION matched against each
//! log group name, searched unanchored — so a leading `^` binds the match to the start of the
//! name, `|` separates alternatives, `.` stands for any one character, and a value of only
//! literal characters is exactly the case-sensitive substring search
//! `DescribeLogGroups$logGroupNamePattern` documents. One pattern therefore selects the same
//! log groups whichever read a client sends it to, and a value that is not a usable expression
//! selects none, which is a success whose `logGroups` is the empty list rather than a refusal.
//!
//! The table spans what that rule generalises over: a literal value, an anchored one, several
//! alternatives, the wildcard standing for an ordinary character and for a separator, a
//! quantifier, a character class, a value differing from a name only in case, the empty value,
//! and a value that is no expression at all — against names spanning the punctuation
//! `LogGroupName`'s own class admits.

use serde_json::{json, Value};

use crate::harness::Logs;

/// The reads under test: the one the pattern is a `skip_validation` member of, and the one
/// whose member publishes the pattern grammar.
const DESCRIBE: &str = "DescribeLogGroups";
const LIST: &str = "ListLogGroups";

/// The log groups every row is answered from, in the ASCII order a listing reports them in
/// ("The results are ASCII-sorted by log group name"). They span the punctuation
/// `LogGroupName`'s pattern (`^[\.\-_/#A-Za-z0-9]+$`) admits, and two of them differ only in
/// the character between `alpha` and `app` — which is what tells a wildcard from a literal.
const GROUPS: [&str; 6] = [
    "/aws/lambda/checkout",
    "/aws/lambda/orders",
    "alpha-app-logs",
    "alpha.app-logs",
    "beta_app#logs",
    "gamma/app/logs",
];

/// One row of the table: the pattern, the names it selects, and whether the grammar the LIST
/// member publishes admits the value — that member refuses anything outside
/// `[\.\-_/#A-Za-z0-9]`, `^` and `|`, or shorter than three characters, so only the rows
/// inside it can be asked of both reads.
struct Row {
    case: &'static str,
    pattern: &'static str,
    selects: Vec<&'static str>,
    published_by_the_list_member: bool,
}

/// The table.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a literal value is searched anywhere in the name",
            pattern: "app-logs",
            selects: vec!["alpha-app-logs", "alpha.app-logs"],
            published_by_the_list_member: true,
        },
        Row {
            case: "a literal value no name holds",
            pattern: "payments",
            selects: vec![],
            published_by_the_list_member: true,
        },
        Row {
            case: "the anchor binds the match to the start of the name",
            pattern: "^alpha",
            selects: vec!["alpha-app-logs", "alpha.app-logs"],
            published_by_the_list_member: true,
        },
        Row {
            case: "the same text unanchored matches a name that only contains it",
            pattern: "app",
            selects: vec![
                "alpha-app-logs",
                "alpha.app-logs",
                "beta_app#logs",
                "gamma/app/logs",
            ],
            published_by_the_list_member: true,
        },
        Row {
            case: "anchored text no name starts with",
            pattern: "^app",
            selects: vec![],
            published_by_the_list_member: true,
        },
        Row {
            case: "alternatives, one anchored and one not",
            pattern: "^/aws/lambda|gamma",
            selects: vec![
                "/aws/lambda/checkout",
                "/aws/lambda/orders",
                "gamma/app/logs",
            ],
            published_by_the_list_member: true,
        },
        Row {
            case: "the wildcard stands for any one character",
            pattern: "alpha.app",
            selects: vec!["alpha-app-logs", "alpha.app-logs"],
            published_by_the_list_member: true,
        },
        Row {
            case: "the wildcard stands for a separator too",
            pattern: "gamma.app.logs",
            selects: vec!["gamma/app/logs"],
            published_by_the_list_member: true,
        },
        Row {
            case: "the match is case sensitive",
            pattern: "ALPHA",
            selects: vec![],
            published_by_the_list_member: true,
        },
        Row {
            case: "a quantified expression",
            pattern: "alpha-*app",
            selects: vec!["alpha-app-logs"],
            published_by_the_list_member: false,
        },
        Row {
            case: "a character class, anchored",
            pattern: "^[ab]",
            selects: vec!["alpha-app-logs", "alpha.app-logs", "beta_app#logs"],
            published_by_the_list_member: false,
        },
        Row {
            case: "the empty value matches every name",
            pattern: "",
            selects: GROUPS.to_vec(),
            published_by_the_list_member: false,
        },
    ]
}

/// The log group names one read reports, in the order it reports them.
async fn selected(logs: &Logs, operation: &str, case: &str, pattern: &str) -> Vec<String> {
    let page = logs
        .ok(operation, &json!({"logGroupNamePattern": pattern}))
        .await;
    page.get("logGroups")
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("case {case:?}: {operation} reports logGroups, got {page}"))
        .iter()
        .map(|group| {
            group
                .get("logGroupName")
                .and_then(Value::as_str)
                .unwrap_or_else(|| {
                    panic!("case {case:?}: every reported group carries a name, got {group}")
                })
                .to_string()
        })
        .collect()
}

/// The account of [`GROUPS`], created over the wire.
async fn account_with_groups() -> Logs {
    let logs = Logs::new();
    for name in GROUPS {
        logs.ok("CreateLogGroup", &json!({"logGroupName": name}))
            .await;
    }
    logs
}

/// Every row: the pattern selects exactly the names its expression matches, and the two reads
/// that take the value agree wherever both admit it.
#[tokio::test]
async fn a_pattern_selects_the_names_its_expression_matches() {
    let logs = account_with_groups().await;

    for row in rows() {
        let expected: Vec<String> = row.selects.iter().map(ToString::to_string).collect();
        let described = selected(&logs, DESCRIBE, row.case, row.pattern).await;
        assert_eq!(
            described, expected,
            "case {:?} ({:?}): expected {expected:?} from {DESCRIBE}, got {described:?}",
            row.case, row.pattern
        );

        if row.published_by_the_list_member {
            let listed = selected(&logs, LIST, row.case, row.pattern).await;
            assert_eq!(
                listed, expected,
                "case {:?} ({:?}): one pattern selects the same groups through {LIST}, expected \
                 {expected:?}, got {listed:?}",
                row.case, row.pattern
            );
        }
    }
}

/// A value that is not a usable expression selects no log group, which the read SERVES as an
/// empty list rather than refusing: the value is matched against names rather than validated.
#[tokio::test]
async fn a_value_that_is_no_expression_selects_nothing_and_is_served() {
    let logs = account_with_groups().await;

    // (case, the value) — each one the regular-expression engine cannot compile.
    for (case, pattern) in [
        ("an unclosed character class", "alpha["),
        ("an unclosed group", "(alpha"),
        ("a quantifier with nothing to quantify", "*logs"),
        ("an unclosed repetition", "alpha{2"),
        ("a dangling escape", r"alpha\"),
    ] {
        let (status, page) = logs
            .call(DESCRIBE, &json!({"logGroupNamePattern": pattern}))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?} ({pattern:?}): a value that matches nothing is served, got {status} \
             {page}"
        );
        assert_eq!(
            page.get("logGroups").and_then(Value::as_array),
            Some(&Vec::new()),
            "case {case:?} ({pattern:?}): expected logGroups reported as an empty list, got \
             {page}"
        );
    }
}

/// Selecting by a pattern is a read: it changes nothing a later caller sees, so the same
/// pattern asked twice selects the same names and the account still holds every group.
#[tokio::test]
async fn selecting_by_a_pattern_changes_nothing_a_later_caller_sees() {
    let logs = account_with_groups().await;

    let first = selected(&logs, DESCRIBE, "twice", "app").await;
    let second = selected(&logs, DESCRIBE, "twice", "app").await;
    assert_eq!(
        second, first,
        "case \"twice\": a search is repeatable, got {second:?} after {first:?}"
    );

    let all = selected(&logs, DESCRIBE, "every group", "").await;
    assert_eq!(
        all,
        GROUPS.iter().map(ToString::to_string).collect::<Vec<_>>(),
        "case \"every group\": the account still holds every log group, got {all:?}"
    );
}
