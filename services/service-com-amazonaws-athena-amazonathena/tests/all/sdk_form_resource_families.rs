// SPDX-License-Identifier: CC0-1.0

//! Every resource family a client of this service reads, addressed the way an AWS SDK and the
//! AWS CLI address it: `POST /` with `X-Amz-Target: AmazonAthena.<Operation>` and the whole
//! input as a JSON body.
//!
//! THE RULE UNDER TEST: a request is resolved to the operation its target NAMES and answered by
//! that operation itself — its modelled output, computed from this service's own state, or one
//! of the errors that operation declares, carrying that error's own wire shape, its own HTTP
//! status and its own refusal class — so no call of this service is answered by the framework's
//! unroutable-request renderer (HTTP 501, code `NotImplemented`), which is outside this
//! service's response surface altogether: the model declares no such error and binds no
//! operation to `POST /`, so a client branching on a modelled error code never matches it.
//!
//! Which form a request is served in, and in which codec and envelope, is stated once in
//! `src/service/rpc_wire_form.rs` and asserted by `crate::rpc_wire_form` and
//! `crate::rpc_form_operation_census`; what is added here is the ANSWER SURFACE each resource
//! family keeps when it is reached in that form, which those suites do not drive: the census
//! hands every operation an empty input and judges the answer against the model's required
//! members alone, and the wire-form suites drive the workgroup, tagging, saved-query and
//! prepared-statement paths. The rows
//! below therefore differ along the resource family addressed (the account's default workgroup
//! and a created one, a capacity reservation, a data catalog, a saved query, a prepared
//! statement, a database of the account's Data Catalog, a Spark session, a notebook's session
//! roster and a session's dashboard), along the modelled method of the operation that answers,
//! along the error SHAPE a refusal names (`InvalidRequestException`, `ResourceNotFoundException`
//! and `MetadataException` are each reached in this form) and along the layer that answers (a
//! handler's own miss, a rule it enforces, and the metadata plane it reads through).
//!
//! Every client error any of these operations declares is HTTP 400
//! (`smithy_query(query="operation",operation="GetWorkGroup,DeleteWorkGroup,CreateCapacityReservation,GetCapacityReservation,GetDataCatalog,GetNamedQuery,GetPreparedStatement,GetDatabase,GetSession,GetSessionStatus,GetSessionEndpoint,GetResourceDashboard,ListNotebookSessions")`),
//! so each refused row is judged against that status.
//!
//! Athena is mounted beside Glue on ONE shared engine, because the account's Data Catalog is
//! Glue's own store, and nothing here waits on the wall clock.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_athena_amazonathena::state::{
    capacity_dpus_not_in_increments, capacity_reservation_not_found, data_catalog_not_found,
    database_not_found, metadata_catalog_not_found, named_query_not_found,
    no_prepared_statement_with_name, notebook_not_found, CAPACITY_DPUS_INCREMENT,
    DATA_CATALOG_TYPE_GLUE, DEFAULT_WORK_GROUP, ERROR_CODE_INVALID_INPUT,
    ERROR_CODE_NAMED_QUERY_NOT_FOUND, ERROR_CODE_NOTEBOOK_NOT_FOUND, ERROR_CODE_UNAUTHORIZED,
    PRIMARY_WORK_GROUP_NOT_DELETABLE, RESOURCE_ARN_NOT_FOUND, SESSION_NOT_FOUND,
    WORK_GROUP_NOT_FOUND,
};

use crate::harness::{error_code, message, rpc, RPC_MEDIA_TYPE, SIGNING_REGION};
use crate::table_metadata::{emulator, glue_ok, GLUE_CATALOG};

/// The workgroup this suite creates, reads back and holds its prepared statement in.
const WORK_GROUP: &str = "sdk-form-wg";

/// The capacity reservation it creates and reads back.
const RESERVATION: &str = "sdk-form-reservation";

/// The data catalog it registers and reads back.
const CATALOG: &str = "sdk_form_catalog";

/// The saved query it creates, and the statement that query holds.
const NAMED_QUERY: &str = "sdk-form-named-query";
const NAMED_QUERY_SQL: &str = "SELECT 1 AS answered";

/// The prepared statement it creates inside [`WORK_GROUP`], and that statement's SQL.
const STATEMENT: &str = "sdk_form_statement";
const STATEMENT_SQL: &str = "SELECT ? AS answered";

/// The database it creates in the account's Data Catalog, which the metadata rows read.
const DATABASE: &str = "sdk_form_db";

/// A well-formed session id nothing was issued under, which the session rows address.
const UNISSUED_SESSION: &str = "6f1c9f2a-0000-4000-8000-0f1c9f2a0000";

/// A session id of the OTHER form this service mints, nothing was issued under either: the
/// `/session/s-<id>` segment is what the ARN expression a dashboard read measures its member
/// against admits (`RESOURCE_ARN_PATTERN`), so a dashboard read addresses a session by one of
/// these.
const UNISSUED_DASHBOARD_SESSION: &str = "s-00000000000f";

/// A well-formed notebook id no notebook is held under, which the notebook row addresses.
const UNISSUED_NOTEBOOK: &str = "3e2a1c4d-0000-4000-8000-0000000000ab";

/// One call in the form an SDK client makes it in, with the two properties that hold of EVERY
/// answer asserted here: the answer is announced under that form's media type, and it is never
/// the framework's unroutable-request refusal — the symptom this rule rules out, named on its
/// own so a regression reads as what it is rather than as an unexpected status.
async fn sdk_call(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let (status, media_type, answer) = rpc(router, operation, body).await;
    assert_eq!(
        media_type.as_deref(),
        Some(RPC_MEDIA_TYPE),
        "case {case:?}: expected {operation} answered under {RPC_MEDIA_TYPE}, got {media_type:?} \
         with {answer:?}"
    );
    let code = error_code(&answer);
    assert!(
        status != 501 && code != "NotImplemented",
        "case {case:?}: expected {operation}'s own answer, got the unroutable-request refusal \
         {status} {code:?}: {:?}",
        message(&answer)
    );
    (status, answer)
}

/// The same call, which must be SERVED, and the answer it was served with.
async fn served(
    router: &MultiServiceRouter,
    case: &str,
    operation: &str,
    body: &Value,
) -> Value {
    let (status, answer) = sdk_call(router, case, operation, body).await;
    assert_eq!(
        status, 200,
        "case {case:?}: {operation} must answer its modelled output, got {status} with {answer:?}"
    );
    answer
}

/// The names a listing reports: the strings of the array at `pointer`, or `member` of each of
/// its entries.
fn listed(answer: &Value, pointer: &str, member: Option<&str>) -> Vec<String> {
    answer
        .pointer(pointer)
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| match member {
                    Some(member) => entry[member].as_str(),
                    None => entry.as_str(),
                })
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// One read in the SDK form: what it addresses, the input it carries, and what its answer must
/// report out of this service's state.
struct Read {
    case: &'static str,
    operation: &'static str,
    body: Value,
    /// `(JSON pointer, value)` pairs the answer must report, each of them written by one of the
    /// calls that seeded the account.
    reports: Vec<(&'static str, Value)>,
    /// For a LISTING: the array its answer carries, the member each entry names itself under
    /// (`None` where the entries are bare strings), and the name that must be among them.
    among: Option<(&'static str, Option<&'static str>, String)>,
}

/// Register everything the reads below report, each written in the SDK form itself, and hand
/// back the router and the `NamedQueryId` the saved query's create minted.
async fn an_account_with_one_of_each() -> (MultiServiceRouter, String) {
    let router = emulator();
    let account = ::engine::emulator_account_id().to_string();

    served(
        &router,
        "the workgroup the rows below address",
        "CreateWorkGroup",
        &json!({ "Name": WORK_GROUP }),
    )
    .await;
    served(
        &router,
        "the capacity reservation",
        "CreateCapacityReservation",
        &json!({ "Name": RESERVATION, "TargetDpus": CAPACITY_DPUS_INCREMENT }),
    )
    .await;
    served(
        &router,
        "the data catalog",
        "CreateDataCatalog",
        &json!({
            "Name": CATALOG,
            "Type": DATA_CATALOG_TYPE_GLUE,
            "Parameters": { "catalog-id": account },
        }),
    )
    .await;
    served(
        &router,
        "the prepared statement",
        "CreatePreparedStatement",
        &json!({
            "WorkGroup": WORK_GROUP,
            "StatementName": STATEMENT,
            "QueryStatement": STATEMENT_SQL,
        }),
    )
    .await;
    let created = served(
        &router,
        "the saved query",
        "CreateNamedQuery",
        &json!({
            "Name": NAMED_QUERY,
            "Database": DATABASE,
            "QueryString": NAMED_QUERY_SQL,
        }),
    )
    .await;
    let named_query_id = created["NamedQueryId"]
        .as_str()
        .unwrap_or_else(|| panic!("CreateNamedQuery must mint an id, got {created:?}"))
        .to_string();

    // The database the metadata rows read lives in the account's Data Catalog, which is Glue's
    // own store, so it is created through Glue exactly as a client creates it.
    glue_ok(
        &router,
        "CreateDatabase",
        &json!({ "DatabaseInput": { "Name": DATABASE } }),
    )
    .await;

    (router, named_query_id)
}

/// RULE: a read an SDK client makes is answered by the operation its target names, with the
/// modelled output that operation computes from this service's state — the resource the write
/// before it registered, and the account's own default workgroup, which is there without a
/// create.
#[tokio::test]
async fn every_resource_family_reports_its_modelled_output_in_the_sdk_form() {
    let (router, named_query_id) = an_account_with_one_of_each().await;

    let rows: Vec<Read> = vec![
        Read {
            case: "the account's default workgroup, there without a create",
            operation: "GetWorkGroup",
            body: json!({ "WorkGroup": DEFAULT_WORK_GROUP }),
            reports: vec![("/WorkGroup/Name", json!(DEFAULT_WORK_GROUP))],
            among: None,
        },
        Read {
            case: "a workgroup this account created",
            operation: "GetWorkGroup",
            body: json!({ "WorkGroup": WORK_GROUP }),
            reports: vec![("/WorkGroup/Name", json!(WORK_GROUP))],
            among: None,
        },
        Read {
            case: "a capacity reservation, with the amount its create asked for",
            operation: "GetCapacityReservation",
            body: json!({ "Name": RESERVATION }),
            reports: vec![
                ("/CapacityReservation/Name", json!(RESERVATION)),
                (
                    "/CapacityReservation/TargetDpus",
                    json!(CAPACITY_DPUS_INCREMENT),
                ),
            ],
            among: None,
        },
        Read {
            case: "the account's capacity reservations",
            operation: "ListCapacityReservations",
            body: json!({}),
            reports: Vec::new(),
            among: Some((
                "/CapacityReservations",
                Some("Name"),
                RESERVATION.to_string(),
            )),
        },
        Read {
            case: "a data catalog this account registered",
            operation: "GetDataCatalog",
            body: json!({ "Name": CATALOG }),
            reports: vec![("/DataCatalog/Name", json!(CATALOG))],
            among: None,
        },
        Read {
            case: "the catalogs this account can query, which include the built-in one",
            operation: "ListDataCatalogs",
            body: json!({}),
            reports: Vec::new(),
            among: Some((
                "/DataCatalogsSummary",
                Some("CatalogName"),
                GLUE_CATALOG.to_string(),
            )),
        },
        Read {
            case: "the catalogs this account can query, which include the one it registered",
            operation: "ListDataCatalogs",
            body: json!({}),
            reports: Vec::new(),
            among: Some((
                "/DataCatalogsSummary",
                Some("CatalogName"),
                CATALOG.to_string(),
            )),
        },
        Read {
            case: "a saved query, with the statement it holds",
            operation: "GetNamedQuery",
            body: json!({ "NamedQueryId": named_query_id }),
            reports: vec![
                ("/NamedQuery/Name", json!(NAMED_QUERY)),
                ("/NamedQuery/QueryString", json!(NAMED_QUERY_SQL)),
            ],
            among: None,
        },
        Read {
            case: "the account's saved queries",
            operation: "ListNamedQueries",
            body: json!({}),
            reports: Vec::new(),
            among: Some(("/NamedQueryIds", None, named_query_id.clone())),
        },
        Read {
            case: "a prepared statement, addressed by two members of its own",
            operation: "GetPreparedStatement",
            body: json!({ "WorkGroup": WORK_GROUP, "StatementName": STATEMENT }),
            reports: vec![
                ("/PreparedStatement/StatementName", json!(STATEMENT)),
                ("/PreparedStatement/QueryStatement", json!(STATEMENT_SQL)),
            ],
            among: None,
        },
        Read {
            case: "the prepared statements of that workgroup",
            operation: "ListPreparedStatements",
            body: json!({ "WorkGroup": WORK_GROUP }),
            reports: Vec::new(),
            among: Some((
                "/PreparedStatements",
                Some("StatementName"),
                STATEMENT.to_string(),
            )),
        },
        Read {
            case: "a database of the account's Data Catalog",
            operation: "GetDatabase",
            body: json!({ "CatalogName": GLUE_CATALOG, "DatabaseName": DATABASE }),
            reports: vec![("/Database/Name", json!(DATABASE))],
            among: None,
        },
        Read {
            case: "the databases of that catalog",
            operation: "ListDatabases",
            body: json!({ "CatalogName": GLUE_CATALOG }),
            reports: Vec::new(),
            among: Some(("/DatabaseList", Some("Name"), DATABASE.to_string())),
        },
    ];

    for row in &rows {
        let answer = served(&router, row.case, row.operation, &row.body).await;
        for (pointer, expected) in &row.reports {
            let actual = answer.pointer(pointer).cloned().unwrap_or(Value::Null);
            assert_eq!(
                &actual, expected,
                "case {:?}: expected {} to report {pointer} as {expected:?}, got {actual:?} in \
                 {answer:?}",
                row.case, row.operation
            );
        }
        if let Some((pointer, member, expected)) = &row.among {
            let names = listed(&answer, pointer, *member);
            assert!(
                names.contains(expected),
                "case {:?}: expected {} to report {expected:?} among {pointer}, got {names:?} in \
                 {answer:?}",
                row.case,
                row.operation
            );
        }
    }
}

/// One refusal in the SDK form: what it addresses, the input it carries, and the modelled
/// answer it must keep.
struct Refused {
    case: &'static str,
    operation: &'static str,
    body: Value,
    /// The error SHAPE the wire names (`__type`), which is one of the errors that operation
    /// declares.
    shape: &'static str,
    /// The refusal class the wire carries under both `AthenaErrorCode` and its `ErrorCode`
    /// alias, for a shape that carries one.
    class: Option<&'static str>,
    /// The sentence that refusal states, built from the request's own members where it names
    /// one.
    stated: String,
}

/// The same sentence with the id of the call it answers elided.
///
/// A refusal the metadata plane RELAYS carries the wrapped service's whole report, which names
/// the request that report answered — an id minted for that one call — so the rows below compare
/// the fixed text and the names taken from the request around it rather than one run's id. Every
/// other sentence here carries no such part and passes through unchanged.
fn without_the_relayed_request_id(stated: &str) -> String {
    const MARKER: &str = "Request ID: ";
    let Some(at) = stated.find(MARKER) else {
        return stated.to_string();
    };
    let (head, rest) = stated.split_at(at + MARKER.len());
    let tail = rest.find(';').map_or("", |end| &rest[end..]);
    format!("{head}<the id of this call>{tail}")
}

/// The ARN form a dashboard read addresses a session by, around a session id nothing was
/// issued under: `arn:aws:athena:<region>:<account>:workgroup/<work group>/session/<id>`.
fn session_arn(work_group: &str, session_id: &str) -> String {
    format!(
        "arn:aws:athena:{SIGNING_REGION}:{}:workgroup/{work_group}/session/{session_id}",
        ::engine::emulator_account_id()
    )
}

/// RULE: a refusal an SDK client's call earns is the refusal THAT operation models — its own
/// error shape under the modelled status, its own class, and its own sentence with the variable
/// parts taken from the request — and never the framework's unroutable-request answer.
#[tokio::test]
async fn every_resource_family_states_its_own_modelled_refusal_in_the_sdk_form() {
    let (router, named_query_id) = an_account_with_one_of_each().await;

    // Names, ids and ARNs nothing in this account resolves, each a form a client really sends.
    let absent_work_group = "sdk-form-absent-wg";
    let absent_reservation = "sdk-form-absent-reservation";
    let absent_catalog = "sdk_form_absent_catalog";
    let absent_statement = "sdk_form_absent_statement";
    let absent_database = "sdk_form_absent_db";
    let unminted_query = format!("{named_query_id}z");

    let rows: Vec<Refused> = vec![
        Refused {
            case: "a workgroup this account does not hold",
            operation: "GetWorkGroup",
            body: json!({ "WorkGroup": absent_work_group }),
            shape: "InvalidRequestException",
            class: Some(ERROR_CODE_INVALID_INPUT),
            stated: WORK_GROUP_NOT_FOUND.to_string(),
        },
        Refused {
            case: "the one workgroup a delete cannot remove",
            operation: "DeleteWorkGroup",
            body: json!({ "WorkGroup": DEFAULT_WORK_GROUP }),
            shape: "InvalidRequestException",
            class: Some(ERROR_CODE_INVALID_INPUT),
            stated: PRIMARY_WORK_GROUP_NOT_DELETABLE.to_string(),
        },
        Refused {
            case: "an amount of capacity that is no whole number of blocks",
            operation: "CreateCapacityReservation",
            body: json!({ "Name": "sdk-form-unallocatable", "TargetDpus": 1 }),
            shape: "InvalidRequestException",
            class: Some(ERROR_CODE_INVALID_INPUT),
            stated: capacity_dpus_not_in_increments(),
        },
        Refused {
            case: "a capacity reservation this account does not hold",
            operation: "GetCapacityReservation",
            body: json!({ "Name": absent_reservation }),
            shape: "InvalidRequestException",
            class: Some(ERROR_CODE_INVALID_INPUT),
            stated: capacity_reservation_not_found(absent_reservation),
        },
        Refused {
            case: "a data catalog nothing registered",
            operation: "GetDataCatalog",
            body: json!({ "Name": absent_catalog }),
            shape: "InvalidRequestException",
            class: Some(ERROR_CODE_INVALID_INPUT),
            stated: data_catalog_not_found(absent_catalog),
        },
        Refused {
            case: "a saved query id nothing minted",
            operation: "GetNamedQuery",
            body: json!({ "NamedQueryId": unminted_query }),
            shape: "InvalidRequestException",
            class: Some(ERROR_CODE_NAMED_QUERY_NOT_FOUND),
            stated: named_query_not_found(&unminted_query),
        },
        Refused {
            case: "a statement name the held workgroup carries nothing under",
            operation: "GetPreparedStatement",
            body: json!({ "WorkGroup": WORK_GROUP, "StatementName": absent_statement }),
            shape: "ResourceNotFoundException",
            class: None,
            stated: no_prepared_statement_with_name(absent_statement, WORK_GROUP),
        },
        Refused {
            case: "a metadata read through a catalog nothing registered",
            operation: "GetDatabase",
            body: json!({ "CatalogName": absent_catalog, "DatabaseName": DATABASE }),
            shape: "InvalidRequestException",
            class: Some(ERROR_CODE_INVALID_INPUT),
            stated: metadata_catalog_not_found(absent_catalog),
        },
        Refused {
            case: "a database the account's Data Catalog does not hold",
            operation: "GetDatabase",
            body: json!({ "CatalogName": GLUE_CATALOG, "DatabaseName": absent_database }),
            shape: "MetadataException",
            class: None,
            stated: database_not_found(absent_database),
        },
        Refused {
            case: "a session read on an id nothing was issued under",
            operation: "GetSession",
            body: json!({ "SessionId": UNISSUED_SESSION }),
            shape: "InvalidRequestException",
            class: Some(ERROR_CODE_UNAUTHORIZED),
            stated: SESSION_NOT_FOUND.to_string(),
        },
        Refused {
            case: "a session status read on that id",
            operation: "GetSessionStatus",
            body: json!({ "SessionId": UNISSUED_SESSION }),
            shape: "InvalidRequestException",
            class: Some(ERROR_CODE_UNAUTHORIZED),
            stated: SESSION_NOT_FOUND.to_string(),
        },
        Refused {
            case: "a connection grant for that id",
            operation: "GetSessionEndpoint",
            body: json!({ "SessionId": UNISSUED_SESSION }),
            shape: "InvalidRequestException",
            class: Some(ERROR_CODE_UNAUTHORIZED),
            stated: SESSION_NOT_FOUND.to_string(),
        },
        Refused {
            case: "a dashboard read for an ARN naming no session this account holds",
            operation: "GetResourceDashboard",
            body: json!({ "ResourceARN": session_arn(WORK_GROUP, UNISSUED_DASHBOARD_SESSION) }),
            shape: "InvalidRequestException",
            class: Some(ERROR_CODE_INVALID_INPUT),
            stated: RESOURCE_ARN_NOT_FOUND.to_string(),
        },
        Refused {
            case: "a session roster of a notebook this account does not hold",
            operation: "ListNotebookSessions",
            body: json!({ "NotebookId": UNISSUED_NOTEBOOK }),
            shape: "InvalidRequestException",
            class: Some(ERROR_CODE_NOTEBOOK_NOT_FOUND),
            stated: notebook_not_found(UNISSUED_NOTEBOOK),
        },
    ];

    for row in &rows {
        let (status, answer) = sdk_call(&router, row.case, row.operation, &row.body).await;
        assert_eq!(
            status, 400,
            "case {:?}: expected {} refused under the status its modelled client error carries, \
             got {status} with {answer:?}",
            row.case, row.operation
        );
        let shape = error_code(&answer);
        assert_eq!(
            shape, row.shape,
            "case {:?}: expected {} to name {:?}, got {shape:?} with {answer:?}",
            row.case, row.operation, row.shape
        );
        if let Some(class) = row.class {
            for member in ["AthenaErrorCode", "ErrorCode"] {
                let actual = answer[member].as_str();
                assert_eq!(
                    actual,
                    Some(class),
                    "case {:?}: expected {member} {class:?}, got {actual:?} with {answer:?}",
                    row.case
                );
            }
        }
        let stated = without_the_relayed_request_id(&message(&answer));
        let expected = without_the_relayed_request_id(&row.stated);
        assert_eq!(
            stated, expected,
            "case {:?}: expected the sentence {expected:?}, got {stated:?}",
            row.case
        );
    }
}
