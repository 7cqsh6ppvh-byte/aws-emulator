// SPDX-License-Identifier: CC0-1.0

//! The refusals and the pagination of the Data API, driven end-to-end over the
//! wire: every call below is a real `POST /` with `X-Amz-Target:
//! RedshiftData.<Operation>` dispatched through the router, so what is asserted
//! is the emulator's HTTP behaviour and not a handler's return value.
//!
//! Four RULES, each asserted over a TABLE of inputs rather than one request:
//!
//! 1. a catalogue read whose `Database` the warehouse holds none of cannot
//!    connect, so it is refused as an invalid request carrying the backend's own
//!    fatal line for that connection attempt — the warehouse itself exists, and
//!    only the database the request named does not;
//! 2. a submission naming a `SessionId` this service HOLDS but which cannot take
//!    a statement — one already running a statement, or one its keep-alive clock
//!    has closed — is refused as an invalid request in the service's fixed words
//!    for a session that is not available, and is accepted again as soon as the
//!    session frees; an id naming no session at all is the invalid-input refusal
//!    that reports the id;
//! 3. a continuation token the service did not issue is refused with the message
//!    for the KIND of token it is: a listing's pagination token and a statement
//!    result's fetch token have one sentence each;
//! 4. a result read of a statement with no result to read — one that produced
//!    none, and one that has not stopped running, which is how a long poll that
//!    expires ends — is the missing-result refusal;
//! 5. a listing that fills the page the caller asked for carries the token that
//!    resumes the walk, so the walk ends at the first page the service did not
//!    fill.

use serde_json::{json, Value};

use super::emulator::{
    error_code, id_of, list, wait_for_terminal, Emulator, SHORTEST_MODELLED_WAIT_SECONDS,
};

/// The provisioned cluster every request in this suite is made against.
const CLUSTER: &str = "my-cluster";

/// The fixed words the Data API answers a submission into a session that cannot
/// take it with.
const SESSION_UNAVAILABLE: &str = "Session is not available";

/// The sentence it answers a submission whose `SessionId` selects no session
/// with, around the id that submission supplied.
fn unknown_session(session_id: &str) -> String {
    format!("Session with Id: {session_id} is invalid.")
}

/// The fixed words a listing of the service's OWN records (its statements, its
/// sessions) refuses a continuation token it did not issue with.
const INVALID_PAGINATION_TOKEN: &str = "Invalid token value";

/// The fixed words a CATALOGUE read refuses a continuation token it did not
/// issue with.
const INVALID_CATALOG_PAGINATION_TOKEN: &str = "Invalid pagination token provided.";

/// The fixed words a statement RESULT read refuses a fetch token it did not
/// issue with.
const INVALID_RESULT_TOKEN: &str = "Failed to process fetch result token.";

/// The fixed words a result read of a statement with no result answers.
const NO_RESULT: &str = "Query does not have result. Please check query status with \
                         DescribeStatement.";

/// A `SessionId` in the form the modelled `UUID` pattern accepts that no session
/// was ever minted with.
const ABSENT_SESSION_ID: &str = "3dc6a4b5-5e2b-4b5a-9f1d-6b6d2b6c7a8e";

/// The `Message` an error body carries, or `None` when it carries none.
fn message(response: &Value) -> Option<&str> {
    response["Message"].as_str()
}

/// A request connecting to `database` of the cluster with temporary credentials.
fn connect(database: &str) -> Value {
    json!({"ClusterIdentifier": CLUSTER, "Database": database, "DbUser": "awsuser"})
}

/// Create `database` the only way a database comes into existence here: by
/// running a statement against it.
async fn create_database(emulator: &Emulator, database: &str) {
    let mut request = connect(database);
    request["Sql"] = json!("CREATE TABLE marker (id INTEGER)");
    let response = emulator.execute_and_wait(&request).await;
    assert_eq!(
        response["Status"], "FINISHED",
        "case {database:?}: the statement creating the database must finish, got {response}"
    );
}

// ---------------------------------------------------------------------------
// Rule 1: a database the warehouse holds none of
// ---------------------------------------------------------------------------

/// RULE: every catalogue reader resolves its `Database` against the warehouse
/// before reading anything, and a database the warehouse holds none of is a
/// connection that cannot be made: HTTP 400 `ValidationException` carrying the
/// backend's fatal line, which names the database the REQUEST asked for.
#[tokio::test]
async fn a_database_the_warehouse_does_not_hold_cannot_be_connected_to() {
    let emulator = Emulator::new();
    // One database that does exist, so every refusal below is about the name the
    // request carried and never about an empty warehouse.
    create_database(&emulator, "dev").await;

    // The rows differ along the NAME the request names — its length, its
    // characters and its case — so the message is a template over the request's
    // own value rather than one recorded string.
    let absent = [
        "nodb_absent",
        "a",
        "Reporting_2024",
        "db-with-dashes-and-a-much-longer-name",
    ];

    // Every operation whose input carries `Database` and reads a catalogue.
    // Source: `smithy_query(query="operation",operation="<Operation>")` — each
    // of these four models `Database` and both `ValidationException` (httpError
    // 400) and `ResourceNotFoundException` (httpError 404).
    let readers = ["DescribeTable", "ListSchemas", "ListTables", "ListDatabases"];

    for database in absent {
        let expected = format!("FATAL: database \"{database}\" does not exist");
        for operation in readers {
            let (status, response) = emulator.call(operation, &connect(database)).await;
            assert_eq!(
                status, 400,
                "case {operation} {database:?}: expected 400, got {status} {response}"
            );
            assert_eq!(
                error_code(&response),
                "ValidationException",
                "case {operation} {database:?}: expected ValidationException, got {response}"
            );
            assert_eq!(
                message(&response),
                Some(expected.as_str()),
                "case {operation} {database:?}: expected {expected:?}, got {response}"
            );
        }
    }

    // The control: the database that DOES exist is read, so the refusals above
    // are about the name and never about the operation refusing every request.
    for operation in readers {
        let served = emulator.ok(operation, &connect("dev")).await;
        assert!(
            served.get("Message").is_none(),
            "case {operation}: a database the warehouse holds must be read, got {served}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 2: a session that cannot take a statement
// ---------------------------------------------------------------------------

/// Open a session on `database` and answer its `SessionId`. `keep_alive` is the
/// `SessionKeepAliveSeconds` the submission asks for, so a row can open a
/// session that is already past its own clock.
async fn open_session(emulator: &Emulator, database: &str, keep_alive: i32) -> String {
    let mut request = connect(database);
    request["Sql"] = json!("SELECT 1");
    request["SessionKeepAliveSeconds"] = json!(keep_alive);
    let opened = emulator.execute_and_wait(&request).await;
    assert_eq!(
        opened["Status"], "FINISHED",
        "case {database:?}: the statement opening the session must finish, got {opened}"
    );
    opened["SessionId"]
        .as_str()
        .unwrap_or_else(|| panic!("asking to keep a session alive must mint one: {opened}"))
        .to_string()
}

/// The two submissions that run a statement in a session, as the request each
/// one takes for `session`.
fn submissions_into(session: &str) -> [(&'static str, Value); 2] {
    [
        (
            "ExecuteStatement",
            json!({"SessionId": session, "Sql": "SELECT 4"}),
        ),
        (
            "BatchExecuteStatement",
            json!({"SessionId": session, "Sqls": ["SELECT 4"]}),
        ),
    ]
}

/// RULE: one session is one connection, so a session already running a statement
/// cannot take another and a session its keep-alive clock has closed can take
/// none at all — both refused `ValidationException` with the fixed sentence for a
/// session that is not available, and the busy one accepted again once it frees.
/// A `SessionId` naming NO session is the invalid-input refusal that names it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_cannot_take_a_statement_is_refused() {
    let emulator = Emulator::new();

    // A session whose keep-alive was over the moment its statement finished, so
    // the clock has closed it.
    let closed = open_session(&emulator, "sessions_closed", 0).await;

    // A session that is BUSY: its own database's turn is held by this test, so
    // the statement submitted into it below cannot have stopped while the guard
    // is alive — whatever the host does. The statement CHANGES the database, so
    // it is one that needs that turn: a statement that only reads is served
    // from the copy of the committed database beside it
    // (`state::read_mirror`), which is what lets the submissions of other
    // connections run while one of them holds the database.
    let busy = open_session(&emulator, "sessions_busy", 300).await;
    let held = emulator.hold_turn(CLUSTER, "sessions_busy");
    let queued = emulator
        .ok(
            "ExecuteStatement",
            &json!({"SessionId": &busy, "Sql": "CREATE TABLE holds_the_session (id INTEGER)"}),
        )
        .await;
    assert_eq!(
        queued["Status"], "SUBMITTED",
        "the statement that makes the session busy must be accepted, got {queued}"
    );
    let queued_id = id_of(&queued);

    // Each row is a session this service HOLDS which cannot take a statement,
    // and the rows differ along WHY: one closed by the clock, one busy running a
    // statement.
    for (why, session) in [("a closed session", &closed), ("a busy session", &busy)] {
        for (operation, request) in submissions_into(session) {
            let (status, response) = emulator.call(operation, &request).await;
            assert_eq!(
                status, 400,
                "case {why} on {operation}: expected 400, got {status} {response}"
            );
            assert_eq!(
                error_code(&response),
                "ValidationException",
                "case {why} on {operation}: expected ValidationException, got {response}"
            );
            assert_eq!(
                message(&response),
                Some(SESSION_UNAVAILABLE),
                "case {why} on {operation}: expected {SESSION_UNAVAILABLE:?}, got {response}"
            );
        }
    }

    // A `SessionId` no session was ever minted with is the OTHER answer: there
    // is no session to be unavailable, so the id itself is what the request got
    // wrong and the refusal reports it.
    let expected = unknown_session(ABSENT_SESSION_ID);
    for (operation, request) in submissions_into(ABSENT_SESSION_ID) {
        let (status, response) = emulator.call(operation, &request).await;
        assert_eq!(
            status, 400,
            "case an id naming no session on {operation}: expected 400, got {status} {response}"
        );
        assert_eq!(
            error_code(&response),
            "ValidationException",
            "case an id naming no session on {operation}: expected ValidationException, \
             got {response}"
        );
        assert_eq!(
            message(&response),
            Some(expected.as_str()),
            "case an id naming no session on {operation}: expected {expected:?}, got \
             {response}"
        );
    }

    // The busy session FREES: its statement may run now, and once it has
    // stopped the session takes statements again — which is what makes the
    // refusal above a serialisation and not a permanent rejection.
    drop(held);
    wait_for_terminal(&emulator, "the statement that made the session busy", &queued_id).await;
    let accepted = emulator
        .execute_and_wait(&json!({"SessionId": &busy, "Sql": "SELECT 6"}))
        .await;
    assert_eq!(
        accepted["SessionId"], json!(busy),
        "a statement accepted into the freed session runs in it, got {accepted}"
    );
    let batched = emulator
        .batch_and_wait(&json!({"SessionId": &busy, "Sqls": ["SELECT 7"]}))
        .await;
    assert_eq!(
        batched["SessionId"], json!(busy),
        "a batch accepted into the freed session runs in it, got {batched}"
    );
}

// ---------------------------------------------------------------------------
// Rule 3: a continuation token the service did not issue
// ---------------------------------------------------------------------------

/// RULE: a token is opaque, so a value the service did not issue is refused
/// `ValidationException` at HTTP 400 with the fixed sentence for the KIND of
/// token the operation takes — one for a listing's pagination token, another for
/// a statement result's fetch token.
#[tokio::test]
async fn a_token_the_service_did_not_issue_is_refused_in_the_words_of_its_kind() {
    let emulator = Emulator::new();
    let rows = emulator.run("SELECT 1 AS one").await;
    emulator.run("CREATE TABLE paged (a INTEGER, b INTEGER)").await;
    let mut csv = connect("dev");
    csv["Sql"] = json!("SELECT 2 AS two");
    csv["ResultFormat"] = json!("CSV");
    let csv_rows = id_of(&emulator.execute_and_wait(&csv).await);

    // The rows differ along the FORM of the value: not hexadecimal at all, empty,
    // hexadecimal that decodes to no cursor, a cursor of another operation's
    // kind, and a plausible base64-looking string.
    let forged = [
        "page-two-of-nothing",
        "",
        "6162636465",
        "726f77733a35",
        "c2Vjb25kLXBhZ2U=",
    ];

    // Each row is an operation that takes a `NextToken`, the request that
    // reaches its token check, and the sentence its kind of token is refused
    // with.
    let mut readers: Vec<(&str, Value, &str)> = vec![
        (
            "ListDatabases",
            connect("dev"),
            INVALID_CATALOG_PAGINATION_TOKEN,
        ),
        (
            "ListSchemas",
            connect("dev"),
            INVALID_CATALOG_PAGINATION_TOKEN,
        ),
        (
            "ListTables",
            connect("dev"),
            INVALID_CATALOG_PAGINATION_TOKEN,
        ),
        ("ListStatements", json!({}), INVALID_PAGINATION_TOKEN),
        ("ListSessions", json!({}), INVALID_PAGINATION_TOKEN),
        (
            "GetStatementResult",
            json!({"Id": rows}),
            INVALID_RESULT_TOKEN,
        ),
        (
            "GetStatementResultV2",
            json!({"Id": csv_rows}),
            INVALID_RESULT_TOKEN,
        ),
    ];
    let mut describing = connect("dev");
    describing["Table"] = json!("paged");
    readers.push(("DescribeTable", describing, INVALID_CATALOG_PAGINATION_TOKEN));

    for (operation, base, stated) in &readers {
        for token in forged {
            let mut request = base.clone();
            request["NextToken"] = json!(token);
            let (status, response) = emulator.call(operation, &request).await;
            assert_eq!(
                status, 400,
                "case {operation} {token:?}: expected 400, got {status} {response}"
            );
            assert_eq!(
                error_code(&response),
                "ValidationException",
                "case {operation} {token:?}: expected ValidationException, got {response}"
            );
            assert_eq!(
                message(&response),
                Some(*stated),
                "case {operation} {token:?}: expected {stated:?}, got {response}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Rule 4: a statement with no result to read
// ---------------------------------------------------------------------------

/// RULE: a result read of a statement that has no result to read is the
/// missing-result refusal in the service's fixed words — whether the statement
/// produced no result set at all or has not stopped running, which is how a long
/// poll that expires while the query runs ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_statement_with_no_result_to_read_is_refused_as_a_missing_result() {
    let emulator = Emulator::new();

    // Each row is a reader of a statement's result, the `ResultFormat` the
    // statement it serves is submitted with, and the database that row's
    // statement is submitted against — one queue per row, so each row holds a
    // turn of its own.
    let readers: [(&str, Option<&str>, &str); 2] = [
        ("GetStatementResult", None, "noresult0"),
        ("GetStatementResultV2", Some("CSV"), "noresult1"),
    ];

    for (operation, format, database) in readers {
        // Nothing may run on this database while the guard is alive, so the
        // statement below certainly has not stopped.
        let held = emulator.hold_turn(CLUSTER, database);
        let mut request = connect(database);
        request["Sql"] = json!("SELECT 1");
        if let Some(format) = format {
            request["ResultFormat"] = json!(format);
        }
        let submitted = emulator.ok("ExecuteStatement", &request).await;
        let id = id_of(&submitted);

        // The rows differ along the patience the read asks for: none at all, and
        // a long poll that expires while the statement still cannot run. Both
        // are the same answer, because neither has a result to serve.
        for wait in [None, Some(SHORTEST_MODELLED_WAIT_SECONDS)] {
            let mut read = json!({"Id": &id});
            if let Some(wait) = wait {
                read["WaitTimeSeconds"] = json!(wait);
            }
            let (status, response) = emulator.call(operation, &read).await;
            assert_eq!(
                status, 400,
                "case {operation} waiting {wait:?}: expected 400, got {status} {response}"
            );
            assert_eq!(
                error_code(&response),
                "ResourceNotFoundException",
                "case {operation} waiting {wait:?}: expected ResourceNotFoundException, got \
                 {response}"
            );
            assert_eq!(
                message(&response),
                Some(NO_RESULT),
                "case {operation} waiting {wait:?}: expected {NO_RESULT:?}, got {response}"
            );
        }
        drop(held);
        wait_for_terminal(&emulator, operation, &id).await;

        // A statement that STOPPED without producing a result set is refused the
        // same way, so the refusal is about the result and not about the status.
        let mut ddl = connect(database);
        ddl["Sql"] = json!("CREATE TABLE no_result (a INTEGER)");
        if let Some(format) = format {
            ddl["ResultFormat"] = json!(format);
        }
        let finished = emulator.execute_and_wait(&ddl).await;
        let (status, response) = emulator
            .call(operation, &json!({"Id": id_of(&finished)}))
            .await;
        assert_eq!(
            status, 400,
            "case {operation} on a statement with no result set: expected 400, got {status} \
             {response}"
        );
        assert_eq!(
            message(&response),
            Some(NO_RESULT),
            "case {operation} on a statement with no result set: expected {NO_RESULT:?}, got \
             {response}"
        );

        // And the control: the statement that DID produce rows serves them, so
        // the refusals above are about having no result and never about the
        // reader refusing every read.
        let mut produced = connect(database);
        produced["Sql"] = json!("SELECT 8 AS eight");
        if let Some(format) = format {
            produced["ResultFormat"] = json!(format);
        }
        let produced = emulator.execute_and_wait(&produced).await;
        let served = emulator
            .ok(operation, &json!({"Id": id_of(&produced)}))
            .await;
        assert_eq!(
            list(&served, "Records").len(),
            1,
            "case {operation}: a statement that produced rows must serve them, got {served}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 5: a filled page carries the token that resumes the walk
// ---------------------------------------------------------------------------

/// Walk `operation` from its first page to the last, with `MaxResults` set to
/// `page_size`, and answer the entries of `member` in the order the pages
/// carried them together with how many pages the walk took.
async fn walk(
    emulator: &Emulator,
    operation: &str,
    base: &Value,
    member: &str,
    page_size: usize,
) -> (Vec<Value>, usize) {
    let mut collected: Vec<Value> = Vec::new();
    let mut pages = 0_usize;
    let mut next_token: Option<String> = None;
    loop {
        let mut request = base.clone();
        request["MaxResults"] = json!(page_size);
        if let Some(token) = &next_token {
            request["NextToken"] = json!(token);
        }
        let page = emulator.ok(operation, &request).await;
        let entries = list(&page, member);
        assert!(
            entries.len() <= page_size,
            "case {operation} MaxResults {page_size}, page {pages}: a page holds at most that \
             many entries, got {page}"
        );
        pages += 1;
        assert!(
            pages <= 20,
            "case {operation} MaxResults {page_size}: the walk must end, got {pages} pages"
        );
        let filled = entries.len() == page_size;
        collected.extend(entries);
        match page.get("NextToken").and_then(Value::as_str) {
            Some(token) => {
                assert!(
                    filled,
                    "case {operation} MaxResults {page_size}, page {pages}: a page the service \
                     did not fill ends the walk, so it carries no token, got {page}"
                );
                next_token = Some(token.to_string());
            }
            None => {
                assert!(
                    !filled,
                    "case {operation} MaxResults {page_size}, page {pages}: a page filled to \
                     MaxResults must carry the token that resumes the walk, got {page}"
                );
                break;
            }
        }
    }
    (collected, pages)
}

/// RULE: a listing that fills the page the caller asked for carries the token
/// that resumes the walk — so a listing whose entries exactly fill a page is
/// resumable too — and the walk ends at the first page the service did not fill,
/// having carried every entry exactly once.
#[tokio::test]
async fn a_listing_page_filled_to_max_results_carries_a_continuation_token() {
    let emulator = Emulator::new();
    for database in ["analytics", "dev", "zeta"] {
        create_database(&emulator, database).await;
    }
    emulator
        .run("CREATE TABLE paged (a INTEGER, b INTEGER, c INTEGER)")
        .await;

    // Each row is a listing, the request that reads it, the output member it
    // pages and how many entries that listing holds — so the rows span the
    // warehouse's databases, a database's schemas and a table's columns.
    let listings: [(&str, Value, &str, usize); 3] = [
        ("ListDatabases", connect("dev"), "Databases", 3),
        // The schemas a database is created with: `information_schema`,
        // `pg_catalog` and `public` (`state::schema_catalogue`).
        ("ListSchemas", connect("dev"), "Schemas", 3),
        (
            "DescribeTable",
            {
                let mut request = connect("dev");
                request["Table"] = json!("paged");
                request
            },
            "ColumnList",
            3,
        ),
    ];

    for (operation, base, member, held) in &listings {
        let whole = list(&emulator.ok(operation, base).await, member);
        assert_eq!(
            whole.len(),
            *held,
            "case {operation}: expected {held} entries in one unpaged page, got {whole:?}"
        );

        // Every page size from one entry at a time up to one past the whole
        // listing: the sizes that divide the listing exactly are the rows where
        // the last filled page must still carry a token.
        for page_size in 1..=held + 1 {
            let (collected, pages) = walk(&emulator, operation, base, member, page_size).await;
            assert_eq!(
                collected, whole,
                "case {operation} MaxResults {page_size}: the pages together carry the whole \
                 listing, in the same order"
            );
            let expected_pages = held.div_ceil(page_size) + usize::from(held % page_size == 0);
            assert_eq!(
                pages, expected_pages,
                "case {operation} MaxResults {page_size}: expected {expected_pages} page(s), \
                 walked {pages}"
            );
        }
    }

    // A one-entry listing read one entry at a time is the smallest filled page
    // there is, and it carries a token: the walk is resumable from it, and the
    // page it resumes to is the empty one that ends the walk. The pattern is
    // what narrows the listing to one entry.
    let mut first = connect("dev");
    first["SchemaPattern"] = json!("public");
    first["MaxResults"] = json!(1);
    let first = emulator.ok("ListSchemas", &first).await;
    assert_eq!(
        list(&first, "Schemas").len(),
        1,
        "the pattern narrows the listing to the one schema it names, got {first}"
    );
    let token = first["NextToken"]
        .as_str()
        .unwrap_or_else(|| panic!("a page filled to MaxResults must carry a token: {first}"))
        .to_string();
    let mut resumed = connect("dev");
    resumed["SchemaPattern"] = json!("public");
    resumed["MaxResults"] = json!(1);
    resumed["NextToken"] = json!(token);
    let resumed = emulator.ok("ListSchemas", &resumed).await;
    assert!(
        list(&resumed, "Schemas").is_empty(),
        "the page a token past the last entry resumes to is empty, got {resumed}"
    );
    assert!(
        resumed.get("NextToken").is_none(),
        "the empty page the walk ends on carries no token, got {resumed}"
    );
}
