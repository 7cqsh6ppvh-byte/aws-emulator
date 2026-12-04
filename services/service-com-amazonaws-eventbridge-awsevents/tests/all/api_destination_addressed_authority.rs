// SPDX-License-Identifier: CC0-1.0

//! WHICH ENDPOINT an api-destination request states it was addressed to: the `Host` of the
//! invocation EventBridge builds for an API destination.
//!
//! The RULE pinned here: an api-destination invocation states, as the authority it addressed,
//! the authority of the destination's stored `InvocationEndpoint` — the endpoint's host
//! together with the port it declares whenever that port is not the one its scheme is dialled
//! at by default, and never the userinfo an endpoint may carry — so the field and the request
//! target name ONE endpoint. A destination that dispatches on it (virtual hosting, one front
//! door multiplexing several endpoints) can route the request, and a receiver that verifies a
//! signature covering it computes the value the caller signed.
//!
//! The rows span that class rather than one case: they differ along what the endpoint's
//! authority is made of — no port at all, a port a client has to dial, a loopback address on a
//! high port, the port each of the two schemes is dialled at by default, a cleartext endpoint
//! on another port, an endpoint carrying userinfo, an endpoint whose path carries a wildcard
//! the target fills, and an endpoint that names no authority at all. Every expected value is
//! written in the row rather than imported from the implementation.
//!
//! Each row is stored through the OPERATION that stores one: `CreateApiDestination` over the
//! wire (`awsJson1_1`, `POST /` with `X-Amz-Target`) through the real `MultiServiceRouter`,
//! read back with `DescribeApiDestination`, and the invocation is then built from the value
//! that read reports — so what the request addresses is what a client's own create stored. The
//! one row whose endpoint names no authority at all is driven through the delivery client
//! alone, because whether the operation accepts such a value is a question of its own.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_eventbridge_awsevents::ops::types::HttpParameters;
use service_com_amazonaws_eventbridge_awsevents::state::invocation::{
    api_destination_invocation, ConnectionSecret, Invocation,
};
use service_com_amazonaws_eventbridge_awsevents::state::ComAmazonawsEventbridgeAwseventsState;
use service_com_amazonaws_eventbridge_awsevents::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request below is signed for.
const REGION: &str = "eu-central-1";

/// The field an invocation states the authority it was addressed to in.
const HOST: &str = "host";

/// The emulator: one router carrying only this service over one shared engine, and the engine
/// itself, because the connection an invocation is built from is the STORED one.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

fn emulator() -> Emulator {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    Emulator { router, engine }
}

/// One `awsJson1_1` call to EventBridge over the router.
async fn events(emulator: &Emulator, case: &str, operation: &str, body: &Value) -> Value {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("events.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", format!("AWSEvents.{operation}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDTESTTESTTEST/20260101/{REGION}/events/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(bytes::Bytes::from(body.to_string()))
        .expect("the test request is well formed");
    let response = emulator.router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = response.into_body();
    let parsed = if payload.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice::<Value>(&payload).unwrap_or_else(|error| {
            panic!(
                "case {case:?}: {operation} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&payload)
            )
        })
    };
    assert_eq!(
        status, 200,
        "case {case:?}: expected {operation} to answer 200, got {status} {parsed}"
    );
    parsed
}

/// Create the connection every destination below invokes through, with `parameters` as its
/// `InvocationHttpParameters`, and answer the credential half the STORE holds for it.
async fn given_connection(
    emulator: &Emulator,
    case: &str,
    name: &str,
    parameters: Value,
) -> ConnectionSecret {
    let mut auth = json!({
        "ApiKeyAuthParameters": { "ApiKeyName": "x-api-key", "ApiKeyValue": "sekrit-key" },
    });
    if !parameters.is_null() {
        auth["InvocationHttpParameters"] = parameters;
    }
    events(
        emulator,
        case,
        "CreateConnection",
        &json!({ "Name": name, "AuthorizationType": "API_KEY", "AuthParameters": auth }),
    )
    .await;
    emulator
        .engine
        .state::<ComAmazonawsEventbridgeAwseventsState>()
        .lock()
        .connection(name)
        .unwrap_or_else(|| panic!("case {case:?}: the created connection is in the store"))
        .secret
        .clone()
}

/// Store the destination `name` at `endpoint` and answer the `InvocationEndpoint` a read of it
/// reports — the value an invocation of that destination is addressed by.
async fn stored_endpoint(
    emulator: &Emulator,
    case: &str,
    name: &str,
    connection_arn: &str,
    endpoint: &str,
) -> String {
    events(
        emulator,
        case,
        "CreateApiDestination",
        &json!({
            "Name": name,
            "ConnectionArn": connection_arn,
            "InvocationEndpoint": endpoint,
            "HttpMethod": "POST",
        }),
    )
    .await;
    let read = events(
        emulator,
        case,
        "DescribeApiDestination",
        &json!({ "Name": name }),
    )
    .await;
    let reported = read["InvocationEndpoint"].as_str().unwrap_or_default();
    assert_eq!(
        reported, endpoint,
        "case {case:?}: expected the stored endpoint to be the one created, got {read}"
    );
    reported.to_string()
}

/// The `ConnectionArn` a read of the connection `name` reports.
async fn connection_arn(emulator: &Emulator, case: &str, name: &str) -> String {
    let read = events(
        emulator,
        case,
        "DescribeConnection",
        &json!({ "Name": name }),
    )
    .await;
    read["ConnectionArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a ConnectionArn, got {read}"))
        .to_string()
}

/// The value `invocation` carries under `name`, or `None` for a field it does not carry.
fn header<'a>(invocation: &'a Invocation, name: &str) -> Option<&'a str> {
    invocation
        .headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

/// The event envelope every invocation below carries as its body — the shape `PutEvents` hands
/// a target.
fn envelope() -> String {
    json!({
        "version": "0",
        "id": "6f1c0b2a-0000-4000-8000-0000000012ab",
        "detail-type": "Hook Fired",
        "source": "com.demo.webhooks",
        "detail": { "order": "A-1" },
    })
    .to_string()
}

/// One row: the endpoint a destination is created with, and what a request to it addresses.
struct Row {
    case: &'static str,
    endpoint: &'static str,
    /// The `PathParameterValues` the target supplies, for an endpoint carrying a wildcard.
    path_values: &'static [&'static str],
    /// The authority the request states, or `None` for an endpoint naming no authority at all
    /// — nothing to state, and a request that addresses no endpoint.
    host: Option<&'static str>,
    /// The request target the invocation is addressed at, which has to name the same endpoint.
    uri: &'static str,
    /// Whether the row is stored through `CreateApiDestination` first. Every endpoint that
    /// names an authority is; the one that names none is driven through the delivery client
    /// alone, because whether the operation ACCEPTS such a value is a question of its own and
    /// not this suite's — pinning the answer here would freeze whatever it does today.
    stored: bool,
}

fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "an endpoint naming no port",
            endpoint: "https://hooks.example.com/v1/events",
            path_values: &[],
            host: Some("hooks.example.com"),
            uri: "https://hooks.example.com/v1/events",
            stored: true,
        },
        Row {
            // The cause this suite exists for: a port a client has to dial is part of the
            // endpoint, so it is part of what the request states it addressed.
            case: "an endpoint naming a port a client must dial",
            endpoint: "https://hooks.example.com:8443/v1/events",
            path_values: &[],
            host: Some("hooks.example.com:8443"),
            uri: "https://hooks.example.com:8443/v1/events",
            stored: true,
        },
        Row {
            case: "an endpoint on a loopback address and a high port",
            endpoint: "https://127.0.0.1:40445/orders/events",
            path_values: &[],
            host: Some("127.0.0.1:40445"),
            uri: "https://127.0.0.1:40445/orders/events",
            stored: true,
        },
        Row {
            // The port `https` is dialled at by default is not part of an address a client
            // writes, so it is not part of what the request states either.
            case: "an endpoint naming the port https is dialled at by default",
            endpoint: "https://hooks.example.com:443/v1/events",
            path_values: &[],
            host: Some("hooks.example.com"),
            uri: "https://hooks.example.com:443/v1/events",
            stored: true,
        },
        Row {
            case: "a cleartext endpoint naming the port http is dialled at by default",
            endpoint: "http://hooks.example.com:80/v1/events",
            path_values: &[],
            host: Some("hooks.example.com"),
            uri: "http://hooks.example.com:80/v1/events",
            stored: true,
        },
        Row {
            case: "a cleartext endpoint naming another port",
            endpoint: "http://hooks.example.com:8080/v1/events",
            path_values: &[],
            host: Some("hooks.example.com:8080"),
            uri: "http://hooks.example.com:8080/v1/events",
            stored: true,
        },
        Row {
            // Userinfo is no part of the field: the endpoint is still addressed by its host
            // and port, and what the endpoint was stored with ahead of its host stays out of
            // the header.
            case: "an endpoint carrying userinfo",
            endpoint: "https://someone:endpoint-userinfo@hooks.example.com:8443/v1/events",
            path_values: &[],
            host: Some("hooks.example.com:8443"),
            uri: "https://someone:endpoint-userinfo@hooks.example.com:8443/v1/events",
            stored: true,
        },
        Row {
            // Filling the path wildcards moves nothing in the authority.
            case: "an endpoint whose path carries a wildcard the target fills",
            endpoint: "https://hooks.example.com:8443/v1/*/events",
            path_values: &["orders"],
            host: Some("hooks.example.com:8443"),
            uri: "https://hooks.example.com:8443/v1/orders/events",
            stored: true,
        },
        Row {
            case: "an endpoint naming no authority at all",
            endpoint: "/v1/events",
            path_values: &[],
            host: None,
            uri: "/v1/events",
            stored: false,
        },
    ]
}

/// RULE: an api-destination invocation states as its authority the authority of the stored
/// `InvocationEndpoint` — the host, with the port the endpoint declares whenever that port is
/// not its scheme's own default, and never any userinfo — so the field and the request target
/// name one endpoint.
#[tokio::test]
async fn an_api_destination_request_states_the_endpoints_authority() {
    let emulator = emulator();
    let case = "the connection every destination invokes through";
    let secret = given_connection(&emulator, case, "authority-connection", Value::Null).await;
    let arn = connection_arn(&emulator, case, "authority-connection").await;

    for (index, row) in rows().iter().enumerate() {
        let case = row.case;
        let endpoint = match row.stored {
            true => {
                stored_endpoint(
                    &emulator,
                    case,
                    &format!("authority-destination-{index}"),
                    &arn,
                    row.endpoint,
                )
                .await
            }
            false => row.endpoint.to_string(),
        };
        let target = (!row.path_values.is_empty()).then(|| HttpParameters {
            path_parameter_values: Some(
                row.path_values
                    .iter()
                    .map(|value| (*value).to_string())
                    .collect(),
            ),
            header_parameters: None,
            query_string_parameters: None,
        });
        let invocation =
            api_destination_invocation(&endpoint, &secret, target.as_ref(), &envelope());
        let stated = header(&invocation, HOST);
        assert_eq!(
            stated,
            row.host,
            "case {case:?}: expected the request to state the authority {:?}, got {stated:?} \
             (every header: {:?})",
            row.host,
            invocation.headers
        );
        assert_eq!(
            invocation.uri, row.uri,
            "case {case:?}: expected the request to be addressed at {:?}, got {:?}",
            row.uri, invocation.uri
        );
        // What the field states is an authority and nothing else: no userinfo, and no part of
        // the endpoint's path or query.
        if let Some(stated) = stated {
            assert!(
                !stated.contains('@') && !stated.contains('/'),
                "case {case:?}: expected an authority alone, got {stated:?}"
            );
        }
    }
}

/// RULE, from the other side: the authority a request states is the ENDPOINT's and is nothing
/// a parameter of either side may name — a target or a connection naming the field does not
/// address the request somewhere else.
#[tokio::test]
async fn no_parameter_renames_the_endpoint_a_request_addresses() {
    let case = "a target and a connection both naming the authority field";
    let emulator = emulator();
    let secret = given_connection(
        &emulator,
        case,
        "claiming-connection",
        json!({
            "HeaderParameters": [
                { "Key": "Host", "Value": "connection.example.test", "IsValueSecret": false },
            ],
        }),
    )
    .await;
    let arn = connection_arn(&emulator, case, "claiming-connection").await;
    let endpoint = stored_endpoint(
        &emulator,
        case,
        "claiming-destination",
        &arn,
        "https://hooks.example.com:8443/v1/events",
    )
    .await;
    let target = HttpParameters {
        path_parameter_values: None,
        header_parameters: Some(
            [("host".to_string(), "target.example.test".to_string())]
                .into_iter()
                .collect(),
        ),
        query_string_parameters: None,
    };
    let invocation = api_destination_invocation(&endpoint, &secret, Some(&target), &envelope());
    let stated = header(&invocation, HOST);
    assert_eq!(
        stated,
        Some("hooks.example.com:8443"),
        "case {case:?}: expected the request to state the endpoint's own authority, got \
         {stated:?} (every header: {:?})",
        invocation.headers
    );
    // One field, once: a parameter naming it replaced nothing and added nothing.
    let stating = invocation
        .headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case(HOST))
        .count();
    assert_eq!(
        stating, 1,
        "case {case:?}: expected the authority to be stated once, got {:?}",
        invocation.headers
    );
}
