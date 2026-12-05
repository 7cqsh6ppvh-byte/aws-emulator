// SPDX-License-Identifier: CC0-1.0

//! What a continuation token the service did not issue costs a listing of the
//! service's OWN records, over the whole SHAPE of the request it arrives in.
//!
//! RULE under test: a listing of the records this service keeps — the statements
//! submitted to it (`ListStatements`) and the sessions it holds (`ListSessions`) —
//! refuses a `NextToken` it did not issue as `ValidationException` at HTTP 400
//! with the one fixed sentence of that family, whatever ELSE the request carries:
//! the token is judged on its own, so the page size and the filters beside it
//! change neither the status, nor the error code, nor the words. The refusal is
//! about the token and nothing else, so the same request WITHOUT a token is
//! served, a token the listing did issue keeps resolving to the page it was
//! minted for, and the records the listing reports are left as they were.
//!
//! The suites beside this one pin the DISTINCTNESS of the three families'
//! sentences (`unissued_token_sentence_per_family`) and hold every reader that
//! takes a token to its family's sentence (`refusals_and_pagination`); what is
//! pinned HERE is that for a listing of the service's own records the sentence
//! does not depend on the rest of the request, and that the refusal costs the
//! caller nothing but the one rejected call.

use serde_json::{json, Value};

use super::emulator::{error_code, list, Emulator};

/// The provisioned cluster the statements and sessions of this suite run on, the
/// one [`Emulator::run`] submits against.
const CLUSTER: &str = "my-cluster";

/// The database those statements run in.
const DATABASE: &str = "dev";

/// The fixed words a listing of the service's own records refuses a token it did
/// not issue with (`crate::state::INVALID_PAGINATION_TOKEN_MESSAGE`, the sentence
/// the statement and session listings share).
const RECORDS: &str = "Invalid token value";

/// The forms a value the service never minted a token with can take. The rows
/// differ along the FORM of the value, not along its spelling: a plain word, the
/// empty string, hexadecimal that decodes to no cursor at all, a cursor of
/// another reader's family, something base64-shaped, a cursor-looking string that
/// was never encoded, and one far longer than any token this service issues.
const FORGED: [&str; 7] = [
    "not-a-real-token",
    "",
    // hex of "abcde": decodable as bytes, but no cursor.
    "6162636465",
    // hex of "rows:5": a cursor of the RESULT-reading family.
    "726f77733a35",
    "c2Vjb25kLXBhZ2U=",
    "statements:1",
    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
];

/// The `Message` an error body carries, or `None` when it carries none.
fn message(response: &Value) -> Option<&str> {
    response["Message"].as_str()
}

/// The `Id` of every statement a `ListStatements` page reports, in order.
fn ids(page: &Value) -> Vec<String> {
    list(page, "Statements")
        .iter()
        .map(|statement| statement["Id"].as_str().unwrap_or_default().to_string())
        .collect()
}

/// A connection to `DATABASE` of the cluster with temporary credentials.
fn connect() -> Value {
    json!({"ClusterIdentifier": CLUSTER, "Database": DATABASE, "DbUser": "awsuser"})
}

/// Open a session by asking to keep one alive, and return its `SessionId`.
async fn open_session(emulator: &Emulator) -> String {
    let mut request = connect();
    request["Sql"] = json!("SELECT 1");
    request["SessionKeepAliveSeconds"] = json!(300);
    let submitted = emulator.execute_and_wait(&request).await;
    submitted["SessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("asking to keep a session alive must mint one: {submitted}"))
        .to_string()
}

/// Present `operation` with `token` beside the members of `base` and hold the
/// answer to the family's refusal.
async fn assert_refused(emulator: &Emulator, operation: &str, base: &Value, token: &str) {
    let mut request = base.clone();
    request["NextToken"] = json!(token);
    let (status, response) = emulator.call(operation, &request).await;
    assert_eq!(
        status, 400,
        "case {operation} {base} {token:?}: expected 400, got {status} {response}"
    );
    assert_eq!(
        error_code(&response),
        "ValidationException",
        "case {operation} {base} {token:?}: expected ValidationException, got {response}"
    );
    assert_eq!(
        message(&response),
        Some(RECORDS),
        "case {operation} {base} {token:?}: expected {RECORDS:?}, got {response}"
    );
}

/// RULE: the refusal of a token this service did not issue does not depend on
/// what else the request carries — every page size the member admits and every
/// filter the operation documents answers the same status, code and words.
#[tokio::test]
async fn an_unissued_token_is_refused_in_the_same_words_whatever_else_the_request_carries() {
    let emulator = Emulator::new();
    // Records to page, so each refusal below is about the token and not about a
    // listing that had nothing to report anyway.
    emulator.run("SELECT 1 AS one").await;
    emulator.run("SELECT 2 AS two").await;
    let session = open_session(&emulator).await;

    // Each row is a listing of the service's own records and a request shape that
    // reaches its token check: no other member at all, each published bound of
    // `MaxResults` (range 0..100 on `ListStatementsLimit`/`ListSessionsLimit`),
    // and each filter the operation documents.
    let shapes: [(&str, Value); 12] = [
        ("ListStatements", json!({})),
        ("ListStatements", json!({"MaxResults": 0})),
        ("ListStatements", json!({"MaxResults": 1})),
        ("ListStatements", json!({"MaxResults": 100})),
        ("ListStatements", json!({"Status": "ALL"})),
        ("ListStatements", json!({"StatementName": "named"})),
        ("ListStatements", json!({"Database": DATABASE})),
        ("ListStatements", json!({"ClusterIdentifier": CLUSTER})),
        ("ListStatements", json!({"RoleLevel": true})),
        ("ListSessions", json!({})),
        ("ListSessions", json!({"MaxResults": 1, "Status": "AVAILABLE"})),
        ("ListSessions", json!({"SessionId": session})),
    ];

    for (operation, base) in &shapes {
        for token in FORGED {
            assert_refused(&emulator, operation, base, token).await;
        }
    }
}

/// RULE (the control the refusal is read against): the same listings, asked for a
/// page with NO token, are served.
#[tokio::test]
async fn a_listing_of_its_own_records_without_a_token_serves_its_first_page() {
    let emulator = Emulator::new();
    emulator.run("SELECT 1 AS one").await;
    emulator.run("SELECT 2 AS two").await;
    open_session(&emulator).await;

    // Each row is a listing, the request that asks it for one record, and the
    // member its page arrives in.
    let listings: [(&str, Value, &str); 2] = [
        ("ListStatements", json!({"MaxResults": 1}), "Statements"),
        ("ListSessions", json!({"MaxResults": 1}), "Sessions"),
    ];

    for (operation, request, member) in &listings {
        let page = emulator.ok(operation, request).await;
        assert_eq!(
            list(&page, member).len(),
            1,
            "case {operation}: a token-less request must be served one {member} entry, got {page}"
        );
    }
}

/// RULE: the refusal costs the caller nothing but the rejected call — the token
/// the listing DID issue still resolves to the page it was minted for, and the
/// records it reports are the same before and after.
#[tokio::test]
async fn a_refused_token_leaves_the_walk_and_the_records_alone() {
    let emulator = Emulator::new();
    // Three statements, so a one-at-a-time walk has pages left after the first.
    for sql in ["SELECT 1 AS one", "SELECT 2 AS two", "SELECT 3 AS three"] {
        emulator.run(sql).await;
    }

    let everything = emulator.ok("ListStatements", &json!({})).await;
    let first = emulator
        .ok("ListStatements", &json!({"MaxResults": 1}))
        .await;
    let issued = first["NextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a filled page must carry the token that resumes the walk: {first}"))
        .to_string();

    // A forged token presented mid-walk is refused, in its family's words.
    for token in FORGED {
        assert_refused(&emulator, "ListStatements", &json!({"MaxResults": 1}), token).await;
    }

    // The token the listing issued still resolves — twice, to the same page, and
    // to a page that continues the walk rather than restarting it.
    let resume = json!({"MaxResults": 1, "NextToken": issued});
    let second = emulator.ok("ListStatements", &resume).await;
    let again = emulator.ok("ListStatements", &resume).await;
    assert_eq!(
        second["Statements"], again["Statements"],
        "case \"an issued token after a refusal\": it must keep resolving to the same page, got \
         {second} then {again}"
    );
    assert_ne!(
        second["Statements"], first["Statements"],
        "case \"an issued token after a refusal\": the resumed page must continue the walk, got \
         {second} after {first}"
    );

    // No statement was consumed, hidden or minted by the refusals.
    let afterwards = emulator.ok("ListStatements", &json!({})).await;
    assert_eq!(
        ids(&afterwards),
        ids(&everything),
        "the refusals must leave the records the listing reports alone, got {afterwards} after \
         {everything}"
    );
}
