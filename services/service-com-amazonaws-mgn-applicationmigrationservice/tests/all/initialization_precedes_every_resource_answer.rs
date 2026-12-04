// SPDX-License-Identifier: CC0-1.0

//! WHERE the account-initialization gate sits in the order a request is answered in.
//!
//! RULE: Application Migration Service is account-scoped — `InitializeService` "initialize[s]
//! Application Migration Service" for the account a request acts on — so every operation
//! whose model declares `UninitializedAccountException` refuses with it (HTTP
//! 400) while the account it acts on is not initialized. The gate sits in ONE place in the
//! order: AFTER the modelled field
//! constraints of the request's own members, which the front end refuses with its own code
//! whatever the account's state is, and AHEAD of every per-resource
//! answer, so an id nothing holds is answered by the gate rather than by the absence of the
//! resource. Once the account is initialized, each of those requests is answered by the
//! operation's own contract instead.
//!
//! The account this emulator SERVES is initialized from the moment its store exists, so the
//! rows below take that initialization back out first (`Mgn::withdraw_initialization`) to
//! reach the gate's refusal at all.
//!
//! The rows differ along what the rule generalises over: WHICH answer the request would get on
//! an initialized account (a created resource, a resource-not-found, a listing, a modelled
//! field refusal), which member carries the value at fault (a path-free body member, a
//! resource id, a pattern-constrained id), and which resource family the operation belongs to
//! (applications, connectors, source servers).
//!
//! Every assertion drives the request through the router's `dispatch`, so what is pinned is
//! the restJson1 behaviour a client sees. The harness is the one `application_lifecycle.rs`
//! defines.

use serde_json::{json, Value};

use crate::application_lifecycle::{error_code, Mgn};

/// The modelled refusal of an account this service is not initialized in, and the status the
/// model states for it (`smithy_query(query="operation",operation="CreateApplication")`:
/// `UninitializedAccountException`, `httpError` 400).
const UNINITIALIZED: &str = "UninitializedAccountException";

/// The refusal the FRONT END makes of a request body a member of which is outside what its
/// own shape declares — answered before any handler of this service runs, so it carries the
/// front end's code rather than an operation's modelled one.
const BAD_REQUEST: &str = "BadRequestException";

/// The modelled refusal of a resource the account does not hold.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// An `ssmInstanceID` that satisfies the member's own `@pattern`
/// (`(^i-[0-9a-zA-Z]{17}$)|(^mi-[0-9a-zA-Z]{17}$)`) and names no instance, so the request
/// clears the boundary and meets the gate.
const WELL_FORMED_INSTANCE: &str = "i-0123456789abcdefg";

/// An `ssmInstanceID` outside that pattern, which the boundary refuses before any handler
/// runs — whatever the account's state is.
const MALFORMED_INSTANCE: &str = "not-an-instance-id";

/// An `applicationID` of the modelled shape (`^app-[0-9a-zA-Z]{17}$`) that nothing holds.
const UNHELD_APPLICATION: &str = "app-00000000000000000";

/// One row: the case, the operation, the request, and the answer an INITIALIZED account owes
/// it — a status, with the error code the refusals among them carry.
struct Row {
    case: &'static str,
    operation: &'static str,
    body: Value,
    initialized_status: u16,
    initialized_code: Option<&'static str>,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a create whose members are all well formed",
            operation: "CreateApplication",
            body: json!({"name": "billing-app", "description": "demo"}),
            initialized_status: 201,
            initialized_code: None,
        },
        Row {
            case: "a read of the account's source servers",
            operation: "DescribeSourceServers",
            body: json!({}),
            initialized_status: 200,
            initialized_code: None,
        },
        Row {
            case: "an update naming an id nothing holds",
            operation: "UpdateApplication",
            body: json!({"applicationID": UNHELD_APPLICATION, "name": "renamed"}),
            initialized_status: 404,
            initialized_code: Some(NOT_FOUND),
        },
        Row {
            case: "a delete naming an id nothing holds",
            operation: "DeleteApplication",
            body: json!({"applicationID": UNHELD_APPLICATION}),
            initialized_status: 404,
            initialized_code: Some(NOT_FOUND),
        },
        Row {
            case: "a create naming a well-formed id of an instance nothing holds",
            operation: "CreateConnector",
            body: json!({"name": "migration-connector", "ssmInstanceID": WELL_FORMED_INSTANCE}),
            initialized_status: 201,
            initialized_code: None,
        },
    ]
}

/// RULE: while nothing has initialized the account, every one of those requests is the
/// account gate's refusal, and once `InitializeService` has run for it each is the operation's
/// own answer — the per-resource ones included, which is what shows the gate is read ahead of
/// the lookup.
#[tokio::test]
async fn every_gated_request_is_the_gate_until_the_account_is_initialized() {
    for row in rows() {
        // One emulator per row, with the served account's initialization withdrawn: the rule
        // is about the answer a store that is initialized in no account gives.
        let mgn = Mgn::new();
        mgn.withdraw_initialization();
        let (status, answer) = mgn.call(row.operation, &row.body).await;
        assert_eq!(
            (status, error_code(&answer)),
            (400, UNINITIALIZED),
            "case {:?}: an account nothing has initialized means {} must be refused, \
             got {status} with {answer:?}",
            row.case,
            row.operation
        );

        mgn.initialize().await;
        let (status, answer) = mgn.call(row.operation, &row.body).await;
        assert_eq!(
            status, row.initialized_status,
            "case {:?}: an initialized account must be answered {} by {}, got {status} with \
             {answer:?}",
            row.case,
            row.initialized_status,
            row.operation
        );
        if let Some(code) = row.initialized_code {
            assert_eq!(
                error_code(&answer),
                code,
                "case {:?}: the initialized account's refusal must be {code}, got {answer:?}",
                row.case
            );
        }
        assert_ne!(
            error_code(&answer),
            UNINITIALIZED,
            "case {:?}: an initialized account must never be told it is uninitialized, got \
             {answer:?}",
            row.case
        );
    }
}

/// RULE, the other end of the order: a member outside what its own shape declares is refused
/// by the FRONT END whatever the account's state is — before the gate on an uninitialized
/// account, and in place of the create's success on an initialized one — while the same
/// request carrying a WELL-FORMED value of that member meets the gate and then succeeds. The
/// two refusals carry different codes, so a client can tell a typo from an account that has
/// not been onboarded.
#[tokio::test]
async fn a_malformed_member_is_refused_ahead_of_the_gate() {
    let mgn = Mgn::new();
    // The gate's refusal is only reachable for an account nothing has initialized, and the
    // account this emulator serves is initialized from the moment its store exists.
    mgn.withdraw_initialization();
    let malformed = json!({"name": "migration-connector", "ssmInstanceID": MALFORMED_INSTANCE});
    let (status, answer) = mgn.call("CreateConnector", &malformed).await;
    assert_eq!(
        (status, error_code(&answer)),
        (400, BAD_REQUEST),
        "an uninitialized account: a malformed ssmInstanceID must be the front end's field \
         refusal rather than the gate, got {status} with {answer:?}"
    );

    // The same request with a well-formed value of that member clears the boundary and is the
    // gate's refusal instead.
    let well_formed = json!({"name": "migration-connector", "ssmInstanceID": WELL_FORMED_INSTANCE});
    let (status, answer) = mgn.call("CreateConnector", &well_formed).await;
    assert_eq!(
        (status, error_code(&answer)),
        (400, UNINITIALIZED),
        "an uninitialized account: a well-formed ssmInstanceID must clear the boundary and \
         meet the gate, got {status} with {answer:?}"
    );

    // And the field refusal is the member's own, so initializing the account does not make the
    // malformed value acceptable — while the well-formed one now mints a connector.
    mgn.initialize().await;
    let (status, answer) = mgn.call("CreateConnector", &malformed).await;
    assert_eq!(
        (status, error_code(&answer)),
        (400, BAD_REQUEST),
        "an initialized account: a malformed ssmInstanceID must still be the field refusal, \
         got {status} with {answer:?}"
    );
    let (status, answer) = mgn.call("CreateConnector", &well_formed).await;
    assert_eq!(
        status, 201,
        "an initialized account: the well-formed request must mint a connector, got {status} \
         with {answer:?}"
    );
}
