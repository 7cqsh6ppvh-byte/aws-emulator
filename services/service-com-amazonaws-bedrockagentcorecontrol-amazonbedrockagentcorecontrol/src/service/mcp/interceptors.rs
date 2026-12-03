// SPDX-License-Identifier: CC0-1.0

//! The INTERCEPTORS a gateway runs around a call on its MCP surface: the function each
//! configured interceptor names, what it is handed at each interception point, and what
//! the gateway does with the output it returns.
//!
//! # What an interceptor is
//!
//! "Gateway interceptors allow custom code to be invoked at specific points during a
//! gateway invocation" (`CreateGateway$interceptorConfigurations`). One configuration names
//! the function to invoke ([`state::GatewayInterceptorConfiguration`]'s
//! `interceptor.lambda.arn`), the POINTS of the invocation to invoke it at
//! (`interceptionPoints`, `REQUEST` | `RESPONSE`) and how its input is built
//! (`inputConfiguration`: whether the caller's request headers are passed, and which parts
//! of the payload are excluded from it).
//!
//! # What it is handed, and what it answers
//!
//! The event is VERSIONED, so a function can tell which revision of the contract it was
//! handed ([`INPUT_VERSION_MEMBER`]), and carries the call under the protocol the gateway
//! serves it on ([`MCP_MEMBER`]): the `gatewayRequest` — the raw body as it arrived, the
//! same body parsed, and the caller's headers for a configuration that passes them — and,
//! at the `RESPONSE` point, the `gatewayResponse` the gateway has buffered: the status, the
//! body, and whether the caller is being answered on the event stream.
//!
//! The output is versioned the same way ([`OUTPUT_VERSION_MEMBER`]), and an output that
//! does not declare the version this surface speaks is not an interceptor answer at all:
//! the gateway cannot tell what to do with it, so the call FAILS rather than proceeding as
//! though nothing had been asked. What the output may carry:
//!
//! * a `transformedGatewayRequest`, whose body REPLACES the request from here on — so the
//!   target is invoked with what the interceptor produced;
//! * a `transformedGatewayResponse`, which at the `REQUEST` point SHORT-CIRCUITS the call —
//!   the answer the interceptor returned is what the caller reads and the target is never
//!   invoked, which is how an interceptor denies a call — and at the `RESPONSE` point
//!   REPLACES the answer the caller reads;
//! * neither, which leaves the call as it stands.

use serde_json::{json, Map, Value};
use smithy_server_runtime::OperationContext;

use crate::ops::types::{
    GatewayInterceptorConfiguration, InterceptorConfiguration, InterceptorPayloadExclusionSelector,
};
use crate::state;

/// The member the event declares the contract revision it was built under in.
const INPUT_VERSION_MEMBER: &str = "interceptorInputVersion";

/// The member an interceptor's output declares the contract revision it answers under in.
const OUTPUT_VERSION_MEMBER: &str = "interceptorOutputVersion";

/// The one revision of the interceptor contract this surface speaks, on both sides of it.
const INTERCEPTOR_VERSION: &str = "1.0";

/// The member the event and the output carry the call under: the protocol the gateway
/// serves the call on.
const MCP_MEMBER: &str = "mcp";

/// The member of [`MCP_MEMBER`] carrying the request as it reached the gateway, PARSED.
const GATEWAY_REQUEST_MEMBER: &str = "gatewayRequest";

/// The member of [`MCP_MEMBER`] carrying that same request as it ARRIVED, so an
/// interceptor can read the bytes the caller sent rather than this surface's reading of
/// them.
const RAW_GATEWAY_REQUEST_MEMBER: &str = "rawGatewayRequest";

/// The member of [`MCP_MEMBER`] carrying the answer the gateway has buffered for the
/// caller.
const GATEWAY_RESPONSE_MEMBER: &str = "gatewayResponse";

/// The member of an output carrying the request the interceptor produced in place of the
/// one it was handed.
const TRANSFORMED_REQUEST_MEMBER: &str = "transformedGatewayRequest";

/// The member of an output carrying the answer the interceptor produced: the one the
/// caller reads.
const TRANSFORMED_RESPONSE_MEMBER: &str = "transformedGatewayResponse";

/// The `GatewayInterceptionPoint` members a configuration attaches a function at
/// (`smithy_query shape=GatewayInterceptionPoint`).
pub const POINT_REQUEST: &str = "REQUEST";
/// See [`POINT_REQUEST`].
pub const POINT_RESPONSE: &str = "RESPONSE";

/// The `InterceptorPayloadExclusion` member that withholds the answer's body from the
/// event (`smithy_query shape=InterceptorPayloadExclusion`).
const EXCLUDE_RESPONSE_BODY: &str = "RESPONSE_BODY";

/// One interceptor of a gateway, as the surface running it reads its configuration.
#[derive(Debug, Clone)]
pub struct ConfiguredInterceptor {
    /// The function to invoke.
    pub arn: String,
    /// The points of the invocation it is attached at.
    pub points: Vec<String>,
    /// Whether the caller's request headers are part of its input.
    pub pass_request_headers: bool,
    /// Whether the answer's BODY is withheld from its input.
    pub exclude_response_body: bool,
}

impl ConfiguredInterceptor {
    /// The interceptors `configured` attaches, in the order the gateway holds them. A
    /// configuration whose interceptor names no function invokes nothing, so it is not one.
    pub fn of(configured: Option<&Vec<GatewayInterceptorConfiguration>>) -> Vec<Self> {
        configured
            .map(Vec::as_slice)
            .unwrap_or_default()
            .iter()
            .map(|configuration| {
                let InterceptorConfiguration::Lambda(lambda) = &configuration.interceptor;
                Self {
                    arn: lambda.arn.clone(),
                    points: configuration.interception_points.clone(),
                    pass_request_headers: configuration
                        .input_configuration
                        .as_ref()
                        .is_some_and(|input| input.pass_request_headers),
                    exclude_response_body: configuration
                        .input_configuration
                        .as_ref()
                        .and_then(|input| input.payload_filter.as_ref())
                        .is_some_and(|filter| {
                            filter.exclude.iter().any(|selector| match selector {
                                InterceptorPayloadExclusionSelector::Field(field) => {
                                    field == EXCLUDE_RESPONSE_BODY
                                }
                            })
                        }),
                }
            })
            .collect()
    }

    /// Whether this interceptor is attached at `point`.
    pub fn runs_at(&self, point: &str) -> bool {
        self.points.iter().any(|attached| attached == point)
    }
}

/// The request an interceptor is handed: everything about the call the event carries.
#[derive(Debug, Clone)]
pub struct InterceptedRequest {
    /// The HTTP method the caller reached the endpoint with.
    pub http_method: String,
    /// The path the caller reached: the transport path of the gateway's protocol.
    pub path: String,
    /// The body as it ARRIVED, byte for byte.
    pub raw_body: String,
    /// That same body parsed, which is where the MCP method and the call's parameters are.
    pub body: Value,
    /// The caller's own request headers, for a configuration that passes them.
    pub headers: Map<String, Value>,
}

/// The answer an interceptor at the `RESPONSE` point is handed, and the one a transformed
/// answer replaces it with.
#[derive(Debug, Clone)]
pub struct InterceptedResponse {
    /// The HTTP status the gateway is answering with.
    pub status: u16,
    /// The body it is answering with.
    pub body: Value,
    /// Whether the caller is being answered on MCP's event-stream transport.
    pub streaming: bool,
}

/// What one interceptor's output asks the gateway to do.
#[derive(Debug)]
pub enum Intercepted {
    /// Nothing: the call goes on as it stands.
    Unchanged,
    /// The request the interceptor produced replaces the one it was handed.
    TransformedRequest(Value),
    /// The answer the interceptor produced is the one the caller reads; at the `REQUEST`
    /// point that short-circuits the call, so the target is never reached.
    TransformedResponse(InterceptedResponse),
    /// The interceptor did not answer under this contract, so what the gateway should do
    /// is unknown and the call fails. `detail` says what was wrong with the answer.
    Failed { detail: String },
}

/// Invoke `interceptor` with the call in hand and report what its output asks for.
///
/// Which POINT it is invoked at is settled by the caller, which runs the interceptors
/// attached at that point and hands this the answer the gateway has at that point.
///
/// The function is reached the way a gateway reaches a Lambda target: through the
/// in-process callback, as an invocation whose response is the interceptor's output.
pub async fn apply(
    ctx: &OperationContext<'_>,
    interceptor: &ConfiguredInterceptor,
    request: &InterceptedRequest,
    response: Option<&InterceptedResponse>,
) -> Intercepted {
    let payload = event(interceptor, request, response);
    match state::invoke_lambda_tool(ctx, &interceptor.arn, payload, None).await {
        Ok(invocation) => match invocation.function_error {
            None => read_output(&invocation.payload),
            Some(error) => Intercepted::Failed {
                detail: format!("the interceptor's function failed: {error}"),
            },
        },
        Err(refusal) => Intercepted::Failed {
            detail: format!("the interceptor's function was not invoked: {refusal}"),
        },
    }
}

/// The event one interceptor is invoked with.
///
/// Which POINT it is being invoked at is told by the event's own shape rather than by a
/// member of its own: the answer is part of it only where the gateway HAS one, which is
/// the `RESPONSE` point.
fn event(
    interceptor: &ConfiguredInterceptor,
    request: &InterceptedRequest,
    response: Option<&InterceptedResponse>,
) -> Vec<u8> {
    let mut gateway_request = Map::new();
    gateway_request.insert("httpMethod".to_string(), json!(request.http_method));
    gateway_request.insert("path".to_string(), json!(request.path));
    gateway_request.insert("body".to_string(), request.body.clone());
    // "Indicates whether to pass request headers as input into the interceptor. When set
    // to true, request headers will be passed" — so a configuration that does not set it
    // is handed none, and the member is not carried at all.
    if interceptor.pass_request_headers {
        gateway_request.insert(
            "headers".to_string(),
            Value::Object(request.headers.clone()),
        );
    }
    // The same request as it ARRIVED: the body is the caller's own bytes, not this
    // surface's reading of them.
    let mut raw_request = gateway_request.clone();
    raw_request.insert("body".to_string(), json!(request.raw_body));
    let mut mcp = Map::new();
    mcp.insert(
        GATEWAY_REQUEST_MEMBER.to_string(),
        Value::Object(gateway_request),
    );
    mcp.insert(
        RAW_GATEWAY_REQUEST_MEMBER.to_string(),
        Value::Object(raw_request),
    );
    // The answer is part of the event only where there IS one: at the `REQUEST` point the
    // gateway has not answered anything yet.
    if let Some(answered) = response {
        let mut gateway_response = Map::new();
        gateway_response.insert("statusCode".to_string(), json!(answered.status));
        // The body is withheld where the configuration's payload filter excludes it: the
        // member is still carried, because what the filter removes is the payload and not
        // the shape of the answer.
        gateway_response.insert(
            "body".to_string(),
            match interceptor.exclude_response_body {
                true => Value::Null,
                false => answered.body.clone(),
            },
        );
        gateway_response.insert("isStreamingResponse".to_string(), json!(answered.streaming));
        mcp.insert(
            GATEWAY_RESPONSE_MEMBER.to_string(),
            Value::Object(gateway_response),
        );
    }
    json!({
        INPUT_VERSION_MEMBER: INTERCEPTOR_VERSION,
        MCP_MEMBER: Value::Object(mcp),
    })
    .to_string()
    .into_bytes()
}

/// What an interceptor's output asks for, read off the response payload.
///
/// The VERSION is read first: an output that does not declare the revision this surface
/// speaks is not an answer under this contract, whatever else it carries.
fn read_output(payload: &[u8]) -> Intercepted {
    let Ok(answered) = ::serde_json::from_slice::<Value>(payload) else {
        return Intercepted::Failed {
            detail: "the interceptor's output is not a JSON document".to_string(),
        };
    };
    let stated = answered.get(OUTPUT_VERSION_MEMBER).and_then(Value::as_str);
    if stated != Some(INTERCEPTOR_VERSION) {
        return Intercepted::Failed {
            detail: format!(
                "the interceptor's output declares {OUTPUT_VERSION_MEMBER} {}, and this \
                 gateway speaks {INTERCEPTOR_VERSION}",
                match stated {
                    Some(stated) => format!("'{stated}'"),
                    None => "nothing".to_string(),
                }
            ),
        };
    }
    let Some(mcp) = answered.get(MCP_MEMBER) else {
        return Intercepted::Unchanged;
    };
    if let Some(transformed) = mcp.get(TRANSFORMED_RESPONSE_MEMBER) {
        // The status is the INTERCEPTOR's own value, so it is validated here rather than
        // asserted downstream: a value outside the HTTP status range is no status this
        // surface can answer with, which makes the output one it cannot apply.
        let status = match transformed.get("statusCode") {
            None => ANSWERED_STATUS,
            Some(stated) => match stated
                .as_u64()
                .and_then(|status| u16::try_from(status).ok())
                .filter(|status| (LOWEST_STATUS..=HIGHEST_STATUS).contains(status))
            {
                Some(status) => status,
                None => {
                    return Intercepted::Failed {
                        detail: format!(
                            "the interceptor's answer states {stated} as its status, which is \
                             no HTTP status"
                        ),
                    }
                }
            },
        };
        return Intercepted::TransformedResponse(InterceptedResponse {
            status,
            body: transformed.get("body").cloned().unwrap_or(Value::Null),
            // Which transport the caller is answered on is the CALLER's own statement of
            // what it can read, never the interceptor's.
            streaming: false,
        });
    }
    if let Some(transformed) = mcp.get(TRANSFORMED_REQUEST_MEMBER) {
        if let Some(body) = transformed.get("body") {
            return Intercepted::TransformedRequest(body.clone());
        }
    }
    Intercepted::Unchanged
}

/// The status an answer carries when the interceptor that produced it stated none: the
/// gateway answered the call, which is what a JSON-RPC exchange is reported under whatever
/// the message says.
const ANSWERED_STATUS: u16 = 200;

/// The range an HTTP status code lies in, which is what a status an interceptor states has
/// to be for this surface to answer with it.
const LOWEST_STATUS: u16 = 100;
/// See [`LOWEST_STATUS`].
const HIGHEST_STATUS: u16 = 599;
