// SPDX-License-Identifier: CC0-1.0

//! The ONE Amazon Athena request builder this test binary's suites share.
//!
//! Athena speaks `restJson1`: an operation is named by the HTTP method and URI its model binds
//! it to rather than by an `X-Amz-Target` header, and some of its input members travel OUTSIDE
//! the body — an `@httpLabel` member is a path segment, an `@httpQuery` member a query
//! parameter. So a suite cannot build a request from an operation name and a JSON object
//! without knowing where each member goes.
//!
//! [`ROUTES`] is that knowledge, one row per operation the suites here call, read from that
//! service's own operation contract (which is rendered from its model:
//! `services/service-com-amazonaws-athena-amazonathena/OPERATIONS.md`, each operation's
//! `Route:` line and its `Input:` line). [`athena_request`] turns `(operation, body)` into the
//! request: each `{Member}` of the template is filled from the body and dropped from it, each
//! query-bound member likewise, and whatever members are left are the JSON body.
//!
//! Shared here because `core/router/tests/all` is ONE binary: a route is spelled once, so two
//! suites cannot disagree about which call they are making.

use serde_json::{Map, Value};

/// Percent-encoding one path segment or query value: RFC 3986's unreserved set left literal
/// and everything else escaped, so a path segment carrying a `/` or a `:` stays ONE segment
/// and a query value carrying a `+` or a space is read back as those characters.
///
/// The one this binary already shares (`crate::cloudfront_key_value_store_handshake::segment`)
/// rather than a second copy of it.
use crate::cloudfront_key_value_store_handshake::segment as percent_encoded;

/// Where one Amazon Athena operation's input members go on its `restJson1` wire.
pub struct Route {
    /// The operation's shape name, as a suite names it.
    pub operation: &'static str,
    /// The HTTP method the model binds the operation to.
    pub method: &'static str,
    /// The URI template the model binds the operation to, with one `{Member}` per
    /// `@httpLabel` member.
    pub uri: &'static str,
    /// The members the model binds to the query string; each one's parameter name IS its
    /// member name in this model.
    pub query: &'static [&'static str],
}

/// Shorthand for a row with no query-bound member.
const fn route(operation: &'static str, method: &'static str, uri: &'static str) -> Route {
    Route {
        operation,
        method,
        uri,
        query: &[],
    }
}

/// The operations the suites of this binary call on Amazon Athena, and where each one's input
/// members go. An operation with no row here is one no suite calls, and
/// [`athena_request`] says so rather than guessing a route for it.
pub const ROUTES: &[Route] = &[
    route("StartQueryExecution", "POST", "/query-executions"),
    route(
        "GetQueryExecution",
        "GET",
        "/query-executions/{QueryExecutionId}",
    ),
    Route {
        operation: "GetQueryResults",
        method: "GET",
        uri: "/query-executions/{QueryExecutionId}/results",
        query: &["NextToken", "MaxResults", "QueryResultType"],
    },
    route(
        "StopQueryExecution",
        "POST",
        "/query-executions/{QueryExecutionId}/stop",
    ),
    Route {
        operation: "ListQueryExecutions",
        method: "GET",
        uri: "/query-executions",
        query: &["NextToken", "MaxResults", "WorkGroup"],
    },
    route("CreateWorkGroup", "POST", "/workgroups"),
    route("GetWorkGroup", "GET", "/workgroups/{WorkGroup}"),
    route("UpdateWorkGroup", "PATCH", "/workgroups/{WorkGroup}"),
    Route {
        operation: "DeleteWorkGroup",
        method: "DELETE",
        uri: "/workgroups/{WorkGroup}",
        query: &["RecursiveDeleteOption"],
    },
    route("CreateDataCatalog", "POST", "/data-catalogs"),
    Route {
        operation: "GetDataCatalog",
        method: "GET",
        uri: "/data-catalogs/{Name}",
        query: &["WorkGroup"],
    },
    route("CreateNamedQuery", "POST", "/named-queries"),
    route("GetNamedQuery", "GET", "/named-queries/{NamedQueryId}"),
    route("CreateCapacityReservation", "POST", "/capacity-reservations"),
    route(
        "GetCapacityReservation",
        "GET",
        "/capacity-reservations/{Name}",
    ),
    Route {
        operation: "ListCapacityReservations",
        method: "GET",
        uri: "/capacity-reservations",
        query: &["NextToken", "MaxResults"],
    },
    route(
        "CreatePreparedStatement",
        "POST",
        "/workgroups/{WorkGroup}/prepared-statements",
    ),
    route(
        "GetPreparedStatement",
        "GET",
        "/workgroups/{WorkGroup}/prepared-statements/{StatementName}",
    ),
    Route {
        operation: "ListPreparedStatements",
        method: "GET",
        uri: "/workgroups/{WorkGroup}/prepared-statements",
        query: &["NextToken", "MaxResults"],
    },
    Route {
        operation: "ListNamedQueries",
        method: "GET",
        uri: "/named-queries",
        query: &["NextToken", "MaxResults", "WorkGroup"],
    },
    route(
        "GetCapacityAssignmentConfiguration",
        "GET",
        "/capacity-reservations/{CapacityReservationName}/assignment-configuration",
    ),
    Route {
        operation: "ListTagsForResource",
        method: "GET",
        uri: "/tags/{ResourceARN}",
        query: &["NextToken", "MaxResults"],
    },
];

/// One member's value as a URI carries it: a string as itself, every other scalar as the JSON
/// text of it.
fn uri_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Build the Athena `restJson1` request that calls `operation` with `body`, signed for `region`
/// with `access_key_id` — which is what names both the service the router claims the request
/// for and the principal it speaks for.
pub fn athena_request(
    region: &str,
    access_key_id: &str,
    operation: &str,
    body: &Value,
) -> http::Request<bytes::Bytes> {
    let row = ROUTES
        .iter()
        .find(|row| row.operation == operation)
        .unwrap_or_else(|| {
            panic!("{operation} needs a route row in crate::athena_rest_wire::ROUTES")
        });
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

    // An operation left with no body member sends no body at all, as a client sends none for a
    // read whose whole input is in the URI.
    let payload = if members.is_empty() {
        bytes::Bytes::new()
    } else {
        bytes::Bytes::from(
            serde_json::to_vec(&Value::Object(members)).expect("the request body serializes"),
        )
    };

    http::Request::builder()
        .method(row.method)
        .uri(uri)
        .header("host", format!("athena.{region}.amazonaws.com"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential={access_key_id}/20260101/{region}/athena/\
                 aws4_request, SignedHeaders=host, Signature=not-verified"
            ),
        )
        .header("content-type", "application/json")
        .body(payload)
        .expect("a well-formed request")
}
