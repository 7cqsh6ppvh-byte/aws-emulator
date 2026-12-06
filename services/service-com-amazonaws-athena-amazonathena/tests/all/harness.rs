// SPDX-License-Identifier: CC0-1.0

//! The ONE wire form this crate's suites drive the emulator through: this service's own
//! `restJson1` routes, and the awsJson1_1 front door the OTHER services a suite mounts beside
//! it speak.
//!
//! # Why a route table lives here
//!
//! `restJson1` names an operation by the request's HTTP method and URI rather than by an
//! `X-Amz-Target` header, and it binds some of an operation's input members OUTSIDE the body:
//! an `@httpLabel` member is a path segment, an `@httpQuery` member a query parameter, an
//! `@httpHeader` member a header. So a suite cannot build a request from an operation name and
//! a JSON object without knowing where each member goes.
//!
//! [`ROUTES`] is that knowledge, one row per operation this service binds, transcribed from the
//! crate's own `OPERATIONS.md` (which is rendered from the Smithy model): the method, the URI
//! template, the members bound to the query string and the members bound to a header. One table
//! for the whole binary, so a route is spelled once and every suite's call goes over the same
//! wire a client's does.
//!
//! [`athena_request`] turns `(operation, body)` into that request: each `{Member}` of the
//! template is filled from the body and dropped from it, each query-bound and header-bound
//! member likewise, and whatever members are left are the JSON body. A suite therefore still
//! names an operation and a `json!({ … })` of its input members, exactly as it reads in the
//! model.

use std::sync::Arc;

use serde_json::{json, Map, Value};
use service_com_amazonaws_athena_amazonathena::state::{QUERY_STATE_QUEUED, QUERY_STATE_RUNNING};
use service_com_amazonaws_athena_amazonathena::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The access key id every suite that does not care about the caller signs with: a key
/// neither STS nor IAM holds a record for, which is the position the account's own
/// published credential is in.
pub const ACCOUNT_ACCESS_KEY_ID: &str = "AKIDEXAMPLE";

/// The `X-Amz-Target` prefix a client names THIS service by: the Smithy service shape's local
/// name, `com.amazonaws.athena#AmazonAthena`
/// (`smithy_query(query="service_info",model_path="services/service-com-amazonaws-athena-amazonathena/smithy-model/com-amazonaws-athena-amazonathena.json")`).
pub const TARGET_PREFIX: &str = "AmazonAthena";

/// The Region every request this harness builds is signed for and addressed to, unless the
/// suite names another one ([`athena_request_in`]): the Region a suite whose subject is not
/// WHICH Region it called from calls from.
pub const SIGNING_REGION: &str = "us-east-1";

/// The media type the awsJson `1.1` form carries its bodies under, and the one its answers are
/// announced with.
pub const RPC_MEDIA_TYPE: &str = "application/x-amz-json-1.1";

/// The operation contract, as the scaffold renders it from this service's Smithy model: the
/// source every suite whose expectation is the MODEL's reads it from.
const OPERATIONS: &str = include_str!("../../OPERATIONS.md");

/// Where one modelled operation's input members go on this service's `restJson1` wire.
///
/// `uri` carries one `{Member}` placeholder per `@httpLabel` member; `query` names the
/// `@httpQuery`-bound members (each one's parameter name IS its member name in this model) and
/// `headers` the `@httpHeader`-bound ones, as `(member, header)`. Every other member of the
/// input travels in the JSON body.
pub struct Route {
    /// The operation's shape name, as a suite names it.
    pub operation: &'static str,
    /// The HTTP method the model binds the operation to.
    pub method: &'static str,
    /// The URI template the model binds the operation to.
    pub uri: &'static str,
    /// The members the model binds to the query string.
    pub query: &'static [&'static str],
    /// The members the model binds to a header, as `(member, header name)`.
    pub headers: &'static [(&'static str, &'static str)],
}

/// Shorthand for a row with no query-bound and no header-bound member.
const fn route(operation: &'static str, method: &'static str, uri: &'static str) -> Route {
    Route {
        operation,
        method,
        uri,
        query: &[],
        headers: &[],
    }
}

/// Shorthand for a row whose only out-of-body members are query-bound.
const fn paged(
    operation: &'static str,
    method: &'static str,
    uri: &'static str,
    query: &'static [&'static str],
) -> Route {
    Route {
        operation,
        method,
        uri,
        query,
        headers: &[],
    }
}

/// Every operation this service binds, and where its input members go.
///
/// Transcribed from `services/service-com-amazonaws-athena-amazonathena/OPERATIONS.md`, which
/// is rendered from the Smithy model: the `Route:` line of each operation's section gives the
/// method and the template, and its `Input:` line marks each `@httpLabel`, `@httpQuery` and
/// `@httpHeader` member.
pub const ROUTES: &[Route] = &[
    route(
        "BatchGetNamedQuery",
        "POST",
        "/batch-get-named-queries",
    ),
    route(
        "BatchGetPreparedStatement",
        "POST",
        "/workgroups/{WorkGroup}/batch-get-prepared-statements",
    ),
    route(
        "BatchGetQueryExecution",
        "POST",
        "/batch-get-query-executions",
    ),
    route(
        "CancelCapacityReservation",
        "POST",
        "/capacity-reservations/{Name}/cancel",
    ),
    route("CreateCapacityReservation", "POST", "/capacity-reservations"),
    route("CreateDataCatalog", "POST", "/data-catalogs"),
    route("CreateNamedQuery", "POST", "/named-queries"),
    route(
        "CreateNotebook",
        "POST",
        "/workgroups/{WorkGroup}/notebooks",
    ),
    route(
        "CreatePreparedStatement",
        "POST",
        "/workgroups/{WorkGroup}/prepared-statements",
    ),
    route(
        "CreatePresignedNotebookUrl",
        "POST",
        "/sessions/{SessionId}/presigned-notebook-url",
    ),
    route(
        "CreateSystemTableConfiguration",
        "POST",
        "/system-tables/configurations",
    ),
    route("CreateWorkGroup", "POST", "/workgroups"),
    route(
        "DeleteCapacityReservation",
        "DELETE",
        "/capacity-reservations/{Name}",
    ),
    paged(
        "DeleteDataCatalog",
        "DELETE",
        "/data-catalogs/{Name}",
        &["DeleteCatalogOnly"],
    ),
    route("DeleteNamedQuery", "DELETE", "/named-queries/{NamedQueryId}"),
    route("DeleteNotebook", "DELETE", "/notebooks/{NotebookId}"),
    route(
        "DeletePreparedStatement",
        "DELETE",
        "/workgroups/{WorkGroup}/prepared-statements/{StatementName}",
    ),
    route(
        "DeleteSystemTableConfiguration",
        "DELETE",
        "/system-tables/configurations/{TableName}",
    ),
    paged(
        "DeleteWorkGroup",
        "DELETE",
        "/workgroups/{WorkGroup}",
        &["RecursiveDeleteOption"],
    ),
    route("ExportNotebook", "GET", "/notebooks/{NotebookId}/export"),
    route(
        "GetCalculationExecution",
        "GET",
        "/calculations/{CalculationExecutionId}",
    ),
    route(
        "GetCalculationExecutionCode",
        "GET",
        "/calculations/{CalculationExecutionId}/code",
    ),
    route(
        "GetCalculationExecutionStatus",
        "GET",
        "/calculations/{CalculationExecutionId}/status",
    ),
    route(
        "GetCapacityAssignmentConfiguration",
        "GET",
        "/capacity-reservations/{CapacityReservationName}/assignment-configuration",
    ),
    route("GetCapacityReservation", "GET", "/capacity-reservations/{Name}"),
    paged(
        "GetDatabase",
        "GET",
        "/data-catalogs/{CatalogName}/databases/{DatabaseName}",
        &["WorkGroup"],
    ),
    paged("GetDataCatalog", "GET", "/data-catalogs/{Name}", &["WorkGroup"]),
    route("GetNamedQuery", "GET", "/named-queries/{NamedQueryId}"),
    route(
        "GetNotebookMetadata",
        "GET",
        "/notebooks/{NotebookId}/metadata",
    ),
    route(
        "GetPreparedStatement",
        "GET",
        "/workgroups/{WorkGroup}/prepared-statements/{StatementName}",
    ),
    route(
        "GetQueryExecution",
        "GET",
        "/query-executions/{QueryExecutionId}",
    ),
    paged(
        "GetQueryResults",
        "GET",
        "/query-executions/{QueryExecutionId}/results",
        &["NextToken", "MaxResults", "QueryResultType"],
    ),
    Route {
        operation: "GetQueryResultStream",
        method: "GET",
        uri: "/query-executions/{QueryExecutionId}/result-stream",
        query: &[],
        headers: &[("Range", "range")],
    },
    route(
        "GetQueryRuntimeStatistics",
        "GET",
        "/query-executions/{QueryExecutionId}/runtime-statistics",
    ),
    route("GetResourceDashboard", "GET", "/resource-dashboard/{ResourceARN}"),
    route("GetSession", "GET", "/sessions/{SessionId}"),
    route("GetSessionEndpoint", "GET", "/sessions/{SessionId}/endpoint"),
    route("GetSessionStatus", "GET", "/sessions/{SessionId}/status"),
    route(
        "GetSystemTableConfiguration",
        "GET",
        "/system-tables/configurations/{TableName}",
    ),
    paged(
        "GetTableMetadata",
        "GET",
        "/data-catalogs/{CatalogName}/databases/{DatabaseName}/tables/{TableName}",
        &["WorkGroup"],
    ),
    route("GetWorkGroup", "GET", "/workgroups/{WorkGroup}"),
    route(
        "ImportNotebook",
        "POST",
        "/workgroups/{WorkGroup}/notebooks/import",
    ),
    paged(
        "ListApplicationDPUSizes",
        "GET",
        "/application-dpu-sizes",
        &["MaxResults", "NextToken"],
    ),
    paged(
        "ListCalculationExecutions",
        "GET",
        "/sessions/{SessionId}/calculations",
        &["StateFilter", "MaxResults", "NextToken"],
    ),
    paged(
        "ListCapacityReservations",
        "GET",
        "/capacity-reservations",
        &["NextToken", "MaxResults"],
    ),
    paged(
        "ListDatabases",
        "GET",
        "/data-catalogs/{CatalogName}/databases",
        &["NextToken", "MaxResults", "WorkGroup", "AttributesToGet"],
    ),
    paged(
        "ListDataCatalogs",
        "GET",
        "/data-catalogs",
        &["NextToken", "MaxResults", "WorkGroup"],
    ),
    paged(
        "ListEngineVersions",
        "GET",
        "/engine-versions",
        &["NextToken", "MaxResults"],
    ),
    paged(
        "ListExecutors",
        "GET",
        "/sessions/{SessionId}/executors",
        &["ExecutorStateFilter", "MaxResults", "NextToken"],
    ),
    paged(
        "ListNamedQueries",
        "GET",
        "/named-queries",
        &["NextToken", "MaxResults", "WorkGroup"],
    ),
    route(
        "ListNotebookMetadata",
        "POST",
        "/workgroups/{WorkGroup}/notebooks/list",
    ),
    paged(
        "ListNotebookSessions",
        "GET",
        "/notebooks/{NotebookId}/sessions",
        &["MaxResults", "NextToken"],
    ),
    paged(
        "ListPreparedStatements",
        "GET",
        "/workgroups/{WorkGroup}/prepared-statements",
        &["NextToken", "MaxResults"],
    ),
    paged(
        "ListQueryExecutions",
        "GET",
        "/query-executions",
        &["NextToken", "MaxResults", "WorkGroup"],
    ),
    paged(
        "ListSessions",
        "GET",
        "/workgroups/{WorkGroup}/sessions",
        &["StateFilter", "MaxResults", "NextToken"],
    ),
    paged(
        "ListSystemTableStatuses",
        "GET",
        "/system-tables/statuses",
        &["NextToken", "MaxResults"],
    ),
    paged(
        "ListTableMetadata",
        "GET",
        "/data-catalogs/{CatalogName}/databases/{DatabaseName}/tables",
        &[
            "Expression",
            "NextToken",
            "MaxResults",
            "WorkGroup",
            "AttributesToGet",
        ],
    ),
    paged(
        "ListTagsForResource",
        "GET",
        "/tags/{ResourceARN}",
        &["NextToken", "MaxResults"],
    ),
    paged(
        "ListWorkGroups",
        "GET",
        "/workgroups",
        &["NextToken", "MaxResults"],
    ),
    route(
        "PutCapacityAssignmentConfiguration",
        "PUT",
        "/capacity-reservations/{CapacityReservationName}/assignment-configuration",
    ),
    route(
        "StartCalculationExecution",
        "POST",
        "/sessions/{SessionId}/calculations",
    ),
    route("StartQueryExecution", "POST", "/query-executions"),
    route("StartSession", "POST", "/workgroups/{WorkGroup}/sessions"),
    route(
        "StopCalculationExecution",
        "POST",
        "/calculations/{CalculationExecutionId}/stop",
    ),
    route(
        "StopQueryExecution",
        "POST",
        "/query-executions/{QueryExecutionId}/stop",
    ),
    route("TagResource", "POST", "/tags/{ResourceARN}"),
    route("TerminateSession", "POST", "/sessions/{SessionId}/terminate"),
    paged("UntagResource", "DELETE", "/tags/{ResourceARN}", &["TagKeys"]),
    route(
        "UpdateCapacityReservation",
        "PATCH",
        "/capacity-reservations/{Name}",
    ),
    route("UpdateDataCatalog", "PATCH", "/data-catalogs/{Name}"),
    route("UpdateNamedQuery", "PATCH", "/named-queries/{NamedQueryId}"),
    route("UpdateNotebook", "PATCH", "/notebooks/{NotebookId}"),
    route(
        "UpdateNotebookMetadata",
        "PATCH",
        "/notebooks/{NotebookId}/metadata",
    ),
    route(
        "UpdatePreparedStatement",
        "PATCH",
        "/workgroups/{WorkGroup}/prepared-statements/{StatementName}",
    ),
    route(
        "UpdateSystemTableConfiguration",
        "PATCH",
        "/system-tables/configurations/{TableName}",
    ),
    route("UpdateWorkGroup", "PATCH", "/workgroups/{WorkGroup}"),
];

/// The row [`ROUTES`] holds for `operation`, or `None` when the table holds none.
pub fn route_of(operation: &str) -> Option<&'static Route> {
    ROUTES.iter().find(|row| row.operation == operation)
}

/// What a URI path segment or query value is percent-encoded against: everything outside RFC
/// 3986's UNRESERVED set (`A-Z a-z 0-9 - _ . ~`) is escaped, which is what an AWS SDK sends for
/// a non-greedy `@httpLabel` and for a query parameter, and what the SigV4 canonical request
/// assumes. So a segment carrying a `/` or a `:` stays ONE segment, and a query value carrying a
/// `+` or a space is read back as those characters rather than as a space.
const URI_VALUE: &::percent_encoding::AsciiSet = &::percent_encoding::NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// One value escaped against [`URI_VALUE`], through the maintained encoder this workspace
/// already uses for exactly this.
fn percent_encoded(value: &str) -> String {
    ::percent_encoding::utf8_percent_encode(value, URI_VALUE).to_string()
}

/// One member's value as a URI carries it: a string as itself, every other scalar as the JSON
/// text of it (a number, `true`, `false`), which is what the wire carries for a numeric or
/// boolean member.
fn uri_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Build the `restJson1` request that calls `operation` with `body`, signed for `access_key_id`
/// in [`SIGNING_REGION`] — the Region a suite that does not care which one it is calls from.
///
/// Members of `body` named by the operation's template, query list or header list are routed
/// there; the rest are the JSON body, and an operation left with no body member sends none. A
/// member the template names but the body does not carry is filled with the empty string: an
/// `@httpLabel` member is a path SEGMENT, so there is no way to put its absence on the wire,
/// and what the service does with the request that leaves is what a suite asserting it sees.
///
/// An `operation` [`ROUTES`] holds no row for is addressed as `POST /<operation>`, a method and
/// URI this model binds nothing to: that is what naming an operation this service does not have
/// looks like on a REST wire, where there is no target header to carry the name.
pub fn athena_request(
    access_key_id: &str,
    operation: &str,
    body: &Value,
) -> http::Request<bytes::Bytes> {
    athena_request_in(SIGNING_REGION, access_key_id, operation, body)
}

/// The same request, addressed to `region`'s endpoint and signed for it — what a client that
/// configured another Region sends, which is how a suite whose subject is a REGIONAL resource
/// reaches a second Region.
pub fn athena_request_in(
    region: &str,
    access_key_id: &str,
    operation: &str,
    body: &Value,
) -> http::Request<bytes::Bytes> {
    let host = format!("athena.{region}.amazonaws.com");
    let Some(row) = route_of(operation) else {
        return http::Request::builder()
            .method("POST")
            .uri(format!("/{operation}"))
            .header("host", host)
            .header(
                "authorization",
                authorization_for(access_key_id, region, "athena"),
            )
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(
                serde_json::to_vec(body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
    };
    let mut members: Map<String, Value> = match body {
        Value::Object(map) => map.clone(),
        Value::Null => Map::new(),
        other => panic!("the input of {operation} is a JSON object, got {other}"),
    };

    let mut path = String::new();
    for segment in row.uri.split('/').skip(1) {
        path.push('/');
        match segment
            .strip_prefix('{')
            .and_then(|rest| rest.strip_suffix('}'))
        {
            None => path.push_str(segment),
            Some(member) => {
                let value = members
                    .remove(member)
                    .as_ref()
                    .map(uri_value)
                    .unwrap_or_default();
                path.push_str(&percent_encoded(&value));
            }
        }
    }

    let mut parameters: Vec<String> = Vec::new();
    for member in row.query {
        let Some(value) = members.remove(*member) else {
            continue;
        };
        // A list-valued query member travels as one parameter per element, which is how the
        // front door reads a list off the query string.
        match value {
            Value::Array(elements) => {
                for element in &elements {
                    parameters.push(format!("{member}={}", percent_encoded(&uri_value(element))));
                }
            }
            scalar => parameters.push(format!("{member}={}", percent_encoded(&uri_value(&scalar)))),
        }
    }
    let uri = if parameters.is_empty() {
        path
    } else {
        format!("{path}?{}", parameters.join("&"))
    };

    let mut request = http::Request::builder()
        .method(row.method)
        .uri(uri)
        .header("host", host)
        .header(
            "authorization",
            authorization_for(access_key_id, region, "athena"),
        )
        .header("content-type", "application/json");
    for (member, header) in row.headers {
        if let Some(value) = members.remove(*member) {
            request = request.header(*header, uri_value(&value));
        }
    }

    // An operation left with no body member sends no body at all, as a client sends none for a
    // read whose whole input is in the URI.
    let payload = if members.is_empty() {
        bytes::Bytes::new()
    } else {
        bytes::Bytes::from(
            serde_json::to_vec(&Value::Object(members)).expect("the request body serializes"),
        )
    };
    request.body(payload).expect("a well-formed request")
}

/// Build the awsJson1_1 request that calls `operation` of `service`, whose Smithy service shape
/// is named `target` — the front door every OTHER service a suite mounts beside Athena speaks.
pub fn aws_json_request(
    service: &str,
    target: &str,
    operation: &str,
    body: &Value,
) -> http::Request<bytes::Bytes> {
    aws_json_request_as(service, target, ACCOUNT_ACCESS_KEY_ID, operation, body)
}

/// The same request, signed with `access_key_id` — what names the principal the request speaks
/// for, for a suite whose subject is which caller acted.
pub fn aws_json_request_as(
    service: &str,
    target: &str,
    access_key_id: &str,
    operation: &str,
    body: &Value,
) -> http::Request<bytes::Bytes> {
    http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.us-east-1.amazonaws.com"))
        .header(
            "authorization",
            authorization_for(access_key_id, SIGNING_REGION, service),
        )
        .header("x-amz-target", format!("{target}.{operation}"))
        .header("content-type", "application/x-amz-json-1.1")
        .body(bytes::Bytes::from(
            serde_json::to_vec(body).expect("the request body serializes"),
        ))
        .expect("a well-formed request")
}

/// The ONE SigV4 `Authorization` header this harness builds: the router picks a service by the
/// credential scope's service field, so every request carries one naming the service it
/// addresses (`athena` is this service's `sigv4Name`) and the Region it was addressed to, which
/// is where a handler reads the Region of a call from. Neither the key id
/// nor the signature is a credential: [`router`] turns request authentication off, so
/// nothing here is verified — the key id only names the principal a request speaks for.
fn authorization_for(access_key_id: &str, region: &str, service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 \
         Credential={access_key_id}/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One service mounted on its own engine, reached the way the production router reaches
/// it.
pub fn router() -> MultiServiceRouter {
    engine_and_router().1
}

/// Invoke one operation of THIS service in the awsJson RPC form — `POST /`, the operation in
/// `X-Amz-Target`, the whole input in the body — and answer with the status, the media type the
/// answer was announced under, and the answer itself.
///
/// Shared here because that form is the one an AWS SDK and the AWS CLI address this service in,
/// so every suite driving it goes over one builder and one dispatch.
pub async fn rpc(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, Option<String>, Value) {
    let response = router
        .dispatch(aws_json_request("athena", TARGET_PREFIX, operation, body))
        .await;
    let status = response.status().as_u16();
    let media_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .map(ToString::to_string);
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, media_type, parsed)
}

/// What [`OPERATIONS`] states about ONE operation this service binds.
pub struct OperationContract {
    /// The operation's shape name, as its `## <Operation>` heading gives it.
    pub operation: String,
    /// The HTTP method its `Route:` line names.
    pub method: String,
    /// The URI template that line names.
    pub uri: String,
    /// Its `Input:` line verbatim, empty for an input with no members at all — which carries,
    /// per member, the shape, the constraints, the binding and whether it is `required`.
    pub input: String,
    /// The errors its `Errors:` line names, each with the HTTP status the model gives it.
    pub errors: Vec<(String, u16)>,
}

impl OperationContract {
    /// Whether this operation's input declares a member the request must carry.
    pub fn requires_a_member(&self) -> bool {
        self.input.contains(", required)")
    }
}

/// Every operation [`OPERATIONS`] lists, in the order it lists them.
///
/// The ONE reader of that generated document for this whole test binary, so no two suites can
/// read the contract differently. An operation is a `## <Operation>` heading whose section
/// carries a `- **Route:**` line (the document's other heading describes the wire protocol and
/// carries none); the `- **Input:**` and `- **Errors:**` lines of that section give the rest.
/// Read at COMPILE time, so a suite cannot drift from the crate it checks.
pub fn operation_contracts() -> Vec<OperationContract> {
    let mut contracts: Vec<OperationContract> = Vec::new();
    let mut section: Option<OperationContract> = None;
    for line in OPERATIONS.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            if let Some(previous) = section.take() {
                if !previous.method.is_empty() {
                    contracts.push(previous);
                }
            }
            section = Some(OperationContract {
                operation: heading.trim().to_string(),
                method: String::new(),
                uri: String::new(),
                input: String::new(),
                errors: Vec::new(),
            });
            continue;
        }
        let Some(current) = section.as_mut() else {
            continue;
        };
        if let Some(route) = line.strip_prefix("- **Route:** `") {
            let route = route.trim_end_matches('`');
            let route = route.split(" -> ").next().unwrap_or(route);
            let (method, uri) = route
                .split_once(' ')
                .unwrap_or_else(|| panic!("the route {route:?} names a method and a URI"));
            current.method = method.to_string();
            current.uri = uri.to_string();
        } else if let Some(input) = line.strip_prefix("- **Input:** ") {
            current.input = input.to_string();
        } else if let Some(errors) = line.strip_prefix("- **Errors:** ") {
            current.errors = modelled_errors(errors);
        }
    }
    if let Some(last) = section {
        if !last.method.is_empty() {
            contracts.push(last);
        }
    }
    contracts
}

/// The `(error shape, HTTP status)` pairs an `- **Errors:**` line names, each as
/// `` `<Shape> (HTTP <status>)` ``.
fn modelled_errors(line: &str) -> Vec<(String, u16)> {
    line.split('`')
        .skip(1)
        .step_by(2)
        .filter_map(|entry| {
            let (shape, status) = entry.split_once(" (HTTP ")?;
            let status = status.trim_end_matches(')').trim().parse().ok()?;
            Some((shape.trim().to_string(), status))
        })
        .collect()
}

/// The buckets the suites that share this harness write their query results into.
///
/// Athena verifies the resolved output location before it accepts a submission — one naming
/// a bucket the account does not hold is a location it can neither verify nor create — so
/// the mounting below HOLDS them, exactly as a client creates its results bucket before it
/// runs its first query. A suite with a results bucket of its own holds it itself
/// (`crate::results_bucket::hold_results_bucket`).
const RESULTS_BUCKETS: &[&str] = &["athena-results", "results", "somewhere-else", "later"];

/// The same mounting, handing back the ENGINE as well, for an assertion whose reader is
/// still a scaffold and that therefore has to be made against the store itself.
pub fn engine_and_router() -> (Arc<engine::InMemoryEngine>, MultiServiceRouter) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // Pinned off so a suite does not depend on how the emulator process was started:
    // these tests assert Athena's behaviour, not the emulator's SigV4 check.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    for bucket in RESULTS_BUCKETS {
        crate::results_bucket::hold_bucket(&engine, bucket);
    }
    (engine, router)
}

/// Invoke one operation signed with the account's own published credential, and return
/// `(status, body)`.
pub async fn call(router: &MultiServiceRouter, operation: &str, body: &Value) -> (u16, Value) {
    call_as(router, ACCOUNT_ACCESS_KEY_ID, operation, body).await
}

/// Invoke one operation against `region`'s endpoint, signed for that Region — what a client
/// configured for another Region calls, which is what a suite whose subject is a REGIONAL
/// resource drives.
pub async fn call_in(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let response = router
        .dispatch(athena_request_in(
            region,
            ACCOUNT_ACCESS_KEY_ID,
            operation,
            body,
        ))
        .await;
    let status = response.status().as_u16();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// Invoke one operation signed with `access_key_id` — what names the principal the request
/// speaks for — and return `(status, body)`.
pub async fn call_as(
    router: &MultiServiceRouter,
    access_key_id: &str,
    operation: &str,
    body: &Value,
) -> (u16, Value) {
    let (status, _headers, parsed) = call_reported(router, access_key_id, operation, body).await;
    (status, parsed)
}

/// The same ONE request builder, answering the response's HEADERS beside its status and
/// body — for a suite whose subject is something a response reports in a header rather than
/// in its document, as the request a response names itself with is
/// (`tests/all/response_request_id.rs`).
pub async fn call_reported(
    router: &MultiServiceRouter,
    access_key_id: &str,
    operation: &str,
    body: &Value,
) -> (u16, smithy_server_runtime::http::HeaderMap, Value) {
    let response = router
        .dispatch(athena_request(access_key_id, operation, body))
        .await;
    let status = response.status().as_u16();
    let headers = response.headers().clone();
    let parsed = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, headers, parsed)
}

/// The raw BYTES one operation answered with, beside its status and headers — for a suite
/// whose subject is a response body that is not a JSON document, as a raw result stream is.
pub async fn call_bytes(
    router: &MultiServiceRouter,
    operation: &str,
    body: &Value,
) -> (u16, smithy_server_runtime::http::HeaderMap, Vec<u8>) {
    let response = router
        .dispatch(athena_request(ACCOUNT_ACCESS_KEY_ID, operation, body))
        .await;
    (
        response.status().as_u16(),
        response.headers().clone(),
        response.body().to_vec(),
    )
}

/// Start one query and return the `QueryExecutionId` it minted.
pub async fn start(router: &MultiServiceRouter, body: &Value) -> String {
    let (status, answer) = call(router, "StartQueryExecution", body).await;
    assert_eq!(
        status, 200,
        "StartQueryExecution({body}) must be accepted, got {status} with {answer:?}"
    );
    answer["QueryExecutionId"]
        .as_str()
        .unwrap_or_else(|| panic!("StartQueryExecution must answer with an id, got {answer:?}"))
        .to_string()
}

/// The stored `QueryExecution` of `id`.
pub async fn execution(router: &MultiServiceRouter, id: &str) -> Value {
    let (status, body) = call(router, "GetQueryExecution", &json!({ "QueryExecutionId": id })).await;
    assert_eq!(
        status, 200,
        "GetQueryExecution({id}) must answer 200, got {status} with {body:?}"
    );
    body["QueryExecution"].clone()
}

/// Poll until the execution `id` has reached a terminal state, and return it.
///
/// The CONDITION is what is waited on, not a span: every look asks the service what state
/// the execution is in, and the deadline is far above the span a completion is due after,
/// so a loaded host cannot turn a slow run into a failure. Shared here because every suite
/// that reads a finished query needs it.
pub async fn settled(router: &MultiServiceRouter, id: &str) -> Value {
    for _ in 0..600 {
        let found = execution(router, id).await;
        let state = found["Status"]["State"].as_str().unwrap_or_default();
        if state != QUERY_STATE_QUEUED && state != QUERY_STATE_RUNNING {
            return found;
        }
        ::tokio::time::sleep(::std::time::Duration::from_millis(100)).await;
    }
    panic!("the execution {id} never reached a terminal state");
}

/// The ids `work_group`'s query history holds.
pub async fn history(router: &MultiServiceRouter, work_group: &str) -> Vec<String> {
    let (status, listed) = call(
        router,
        "ListQueryExecutions",
        &json!({ "WorkGroup": work_group, "MaxResults": 50 }),
    )
    .await;
    assert_eq!(
        status, 200,
        "ListQueryExecutions({work_group}) must answer 200, got {status} with {listed:?}"
    );
    listed["QueryExecutionIds"]
        .as_array()
        .unwrap_or(&Vec::new())
        .iter()
        .filter_map(|id| id.as_str().map(str::to_string))
        .collect()
}

/// Create the workgroup `name`, with no configuration of its own.
pub async fn create_work_group(router: &MultiServiceRouter, name: &str) {
    let (status, created) = call(router, "CreateWorkGroup", &json!({ "Name": name })).await;
    assert_eq!(
        status, 200,
        "the workgroup {name} must be created, got {status} with {created:?}"
    );
}

/// A `ClientRequestToken` of the modelled length (32 to 128 characters), built from
/// `seed` so each caller carries its own.
pub fn request_token(seed: &str) -> String {
    format!("{seed:-<32}")
}

/// How long a wait for a transition a capacity reservation's clock owes may take.
///
/// Generous: what a caller asserts is the state the transition reaches, never how fast the
/// host reaches it, so the deadline is only there to fail a wait that will never end.
const RESERVATION_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);

/// How often such a wait looks again.
const RESERVATION_POLL: std::time::Duration = std::time::Duration::from_millis(25);

/// Poll the capacity reservation `name` until it reports `status`, and answer with the
/// `CapacityReservation` that reported it.
///
/// A reservation's status follows from the instants its record holds, so a test waits for
/// the CONDITION — looking again until it holds — rather than sleeping out the span the
/// transition is due after.
pub async fn await_reservation_status(
    router: &MultiServiceRouter,
    name: &str,
    status: &str,
) -> Value {
    let deadline = tokio::time::Instant::now() + RESERVATION_DEADLINE;
    loop {
        let (code, body) = call(router, "GetCapacityReservation", &json!({ "Name": name })).await;
        let reservation = body["CapacityReservation"].clone();
        if code == 200 && reservation["Status"] == json!(status) {
            return reservation;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the reservation {name} must reach {status}, last read {body:?}"
        );
        tokio::time::sleep(RESERVATION_POLL).await;
    }
}

/// The wire error code (`__type`) of an error body, with the shape-id prefix a JSON envelope
/// may carry stripped.
pub fn error_code(body: &Value) -> String {
    let raw = body["__type"].as_str().unwrap_or("<no __type>");
    raw.rsplit(['#', '/']).next().unwrap_or(raw).to_string()
}

/// Assert ONE refusal this service states itself: HTTP 400, the `InvalidRequestException`
/// envelope, the refusal CLASS `code` under BOTH of the names the wire gives it
/// (`AthenaErrorCode` and the `ErrorCode` alias), and `expected_message` word for word.
///
/// Shared here because that envelope is the same for every operation, so a suite asserting
/// it needs no copy of its own; `case` names the row under test in each failure.
pub fn assert_refusal(case: &str, status: u16, body: &Value, code: &str, expected_message: &str) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} with {body:?}"
    );
    assert_eq!(
        error_code(body),
        "InvalidRequestException",
        "case {case:?}: expected InvalidRequestException, got {body:?}"
    );
    for member in ["AthenaErrorCode", "ErrorCode"] {
        assert_eq!(
            body[member].as_str(),
            Some(code),
            "case {case:?}: expected {member} {code:?}, got {body:?}"
        );
    }
    assert_eq!(
        message(body),
        expected_message,
        "case {case:?}: expected the message {expected_message:?}, got {:?}",
        message(body)
    );
}

/// The refusal wording of an error body, under either casing of the `Message` member.
pub fn message(body: &Value) -> String {
    body["Message"]
        .as_str()
        .or_else(|| body["message"].as_str())
        .unwrap_or("<no Message>")
        .to_string()
}

/// One answer to a [`fetch`] of an absolute address this service handed out: the status, the
/// media type it was served under, and its exact bytes.
pub struct Fetched {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: Vec<u8>,
}

/// Follow an ABSOLUTE URL this service handed out, the way a client follows one: a bare
/// `GET` of the address itself, with no `Authorization` header and no body — so what is
/// driven is the request a browser or `curl` sends, not an SDK call.
///
/// Shared here because the dispatch path is the router's own: a suite that follows an
/// address this emulator published needs no transport of its own.
pub async fn fetch(router: &MultiServiceRouter, url: &str) -> Fetched {
    let request = http::Request::builder()
        .method("GET")
        .uri(url)
        .body(bytes::Bytes::new())
        .expect("a test fetch builds");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .map(ToString::to_string);
    Fetched {
        status,
        content_type,
        body: response.body().to_vec(),
    }
}
