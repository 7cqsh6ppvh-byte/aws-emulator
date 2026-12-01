// SPDX-License-Identifier: CC0-1.0

//! The tools a gateway target over an API GATEWAY REST API STAGE contributes to the
//! gateway's MCP surface, and the request a call of one of them makes at that stage.
//!
//! # Where the tools come from
//!
//! Such a target names a REST API and one of its stages, plus the filters and overrides
//! that say which of the api's operations are exposed:
//! `ApiGatewayTargetConfiguration` is `restApiId` + `stage` +
//! `apiGatewayToolConfiguration`, whose `toolFilters` are "path and method patterns to
//! expose as tools using metadata from the REST API's OpenAPI specification" and whose
//! `toolOverrides` are "explicit tool definitions with optional custom names and
//! descriptions". `ApiGatewayToolFilter` states where the names come from: "tool names and
//! descriptions are derived from the `operationId` and `description` fields in the API's
//! exported OpenAPI specification".
//!
//! So the tools of such a target are the METHODS OF THAT API the configuration selects,
//! and nothing is invented for them:
//!
//! * the methods are read from API Gateway itself, through the in-process callback every
//!   emulated service reaches another through ([`discovered_methods`]) — the api's
//!   resources with their methods embedded, which is where a method's verb, its
//!   `operationName` and its request parameters live;
//! * a method is EXPOSED when a filter selects its resource path and its verb
//!   ([`selects`]), or when an override names that path and verb explicitly;
//! * its tool NAME is the `operationId` the api's OpenAPI definition carries for it, which
//!   is the method's own `operationName` ("a human-friendly operation identifier",
//!   `Method$operationName`, exported as `operationId`), or the `name` an override states.
//!   A method the definition names no `operationId` for and no override names contributes
//!   NO tool: there is no name a caller could call it by, and one invented here would name
//!   a tool the api's own definition does not;
//! * its `inputSchema` is the parameters that definition declares for the operation: the
//!   ones the resource's own path template declares, which are always required, and the
//!   ones the method declares in `requestParameters` with the requirement each is declared
//!   with. API Gateway's request parameters are untyped mapping expressions, so each is a
//!   string, exactly as an exported definition types them;
//! * its `description` is the one an override states, and is absent for a tool no override
//!   describes: a method of a REST API carries no description of its own, and MCP leaves a
//!   tool's description optional.
//!
//! Nothing of this is stored on the target: the tools are projected from the api AS IT
//! STANDS whenever the gateway is asked, so a method put on the api, a stage deployed after
//! the target was created and a filter an update rewrote are all reflected by the next
//! `tools/list`. The projection is a READ: it writes nothing, here or in API Gateway.
//!
//! A stage the api does not hold is not serving, so such a target contributes no tool until
//! the stage exists ([`stage_is_deployed`]).
//!
//! # What a call of one of them does
//!
//! A `tools/call` on such a tool is the REQUEST THE METHOD DESCRIBES, made at the stage's
//! invoke endpoint ([`invoke`]): the method's own verb, the resource path with the call's
//! arguments filling the path template, the query-string and header parameters the method
//! declares, and whatever the call carried beside them as the JSON request body.
//!
//! It is made AS THE GATEWAY'S ROLE. "A method whose `authorizationType` is `AWS_IAM`
//! authorizes `execute-api:Invoke` for the principal the request's credential speaks for",
//! so which methods a gateway may reach is decided by the role the gateway was created with
//! — and that decision belongs to the endpoint that serves the stage, not to this module:
//! the request presents a session of the gateway's role ([`role_session`]), and the stage's
//! own answer, refusal included, is what the tool reports. The session is minted by the
//! token service's own mint, lives for the one call and is forgotten on every path out of
//! it, so no credential outlives the call it was minted for.
//!
//! The request goes over the in-process transport
//! ([`::smithy_server_runtime::EmbeddedEmulator::http_connector`]) to this emulator's own
//! endpoint, carrying the api in the path as every reader of this emulator addresses a
//! deployed stage: no socket is opened and no name is resolved.

use ::std::collections::BTreeMap;
use ::std::time::{Duration, SystemTime};

use ::serde_json::{json, Map, Value};
use ::service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_store;
use ::smithy_server_runtime::OperationContext;

use crate::ops::types::{ApiGatewayTargetConfiguration, ApiGatewayToolFilter};

/// The endpoint prefix API Gateway's CONTROL plane is addressed by, which is where the
/// api's resources and methods are read from.
const APIGATEWAY_HOST_PREFIX: &str = "apigateway";

/// The ARN namespace — and SigV4 signing name — of an API Gateway INVOKE endpoint: the
/// `execute-api` service AWS publishes the invoke endpoint and the `execute-api:Invoke`
/// action under, which is not the control plane's own.
const EXECUTE_API_SIGNING_NAME: &str = "execute-api";

/// The reserved path prefix a REST API's invoke endpoint is reached at ON THIS EMULATOR,
/// ahead of the api's own id: a client cannot resolve the host AWS publishes for a stage,
/// so the api id travels in the path instead. It is the addressing the data plane serving
/// those stages reads, and the one every reader of this emulator announces a stage at.
const LOCAL_INVOKE_PREFIX: &str = "_aws/execute-api";

/// The header a temporary credential's session token travels in.
const SESSION_TOKEN_FIELD: &str = "x-amz-security-token";

/// The content type a tool call sends a request body under, which is what decides WHICH of
/// the method's integration request templates renders the call.
const REQUEST_CONTENT_TYPE: &str = "application/json";

/// How long ONE request at a stage is waited for. The transport is in-process, so a stage
/// this emulator serves answers within it many times over; the bound is what keeps a tool
/// call from hanging on a transport that never completes.
const STAGE_TIMEOUT: Duration = Duration::from_secs(5);

/// How many pages of an api's resources one projection reads. A page is asked for at
/// [`RESOURCES_PER_PAGE`], so this covers an api far larger than the quota on resources per
/// api; it is here so the walk is bounded whatever the control plane answers.
const MAX_RESOURCE_PAGES: usize = 20;

/// How many resources one page of the api's resources asks for: `GetResources`' own
/// documented maximum for `limit` ("the maximum value is 500").
const RESOURCES_PER_PAGE: i32 = 500;

/// How long the session one tool call is made with lasts. `sts:AssumeRole` documents 3600
/// seconds as the default duration of a role session ("`DurationSeconds` … Default: 3600
/// seconds"); one call is served well inside it.
const SESSION_SECONDS: i32 = 3600;

/// The range `Role$MaxSessionDuration` may carry: "Minimum value of 3600. Maximum value of
/// 43200" (`UpdateRole`). A stored value outside it is not a maximum AWS could have
/// recorded, so it caps nothing and the default duration stands.
const MAX_SESSION_DURATION_RANGE: ::std::ops::RangeInclusive<i32> = 3600..=43_200;

/// The name of the session a gateway opens of its role to reach a target: what the
/// principal of such a call is named by, which is what a refusal of it blames.
const ROLE_SESSION_NAME: &str = "BedrockAgentCoreGateway";

/// The prefix of a method request parameter mapping expression: a key "matching the pattern
/// of method.request.{location}.{name}" (`Method$requestParameters`).
const REQUEST_PARAMETER_PREFIX: &str = "method.request.";

/// The `{location}` segments a `method.request.{location}.{name}` expression may carry:
/// "where location is querystring, path, or header" (`Method$requestParameters`).
const QUERYSTRING_LOCATION: &str = "querystring.";
/// See [`QUERYSTRING_LOCATION`].
const PATH_LOCATION: &str = "path.";
/// See [`QUERYSTRING_LOCATION`].
const HEADER_LOCATION: &str = "header.";

/// The schema type every parameter of an exported definition carries: API Gateway's method
/// request parameters are untyped mapping expressions, so what a definition can say about
/// one is that it is a string.
const STRING_SCHEMA_TYPE: &str = "string";

/// The JSON Schema type a tool's `inputSchema` is: an object of its parameters.
const OBJECT_SCHEMA_TYPE: &str = "object";

/// What a filter path ends in to select every path UNDER it: "supports exact paths (for
/// example, `/pets`) or wildcard paths (for example, `/pets/*` to match all paths under
/// `/pets`)" (`ApiGatewayToolFilter$filterPath`).
const WILDCARD_SUFFIX: &str = "/*";

/// The characters a PATH value is encoded away from: the delimiters that would move the
/// request out of the segment it fills — the path separator, the query and fragment marks,
/// and the escape itself, so an escaped delimiter cannot arrive as one — plus the ones
/// RFC 3986 does not admit in a URI at all.
///
/// Encoded by the `percent-encoding` crate under this set, as every other request this
/// tree makes at a deployed stage encodes a supplied path value.
const PATH_VALUE: &::percent_encoding::AsciiSet = &::percent_encoding::CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'/')
    .add(b'<')
    .add(b'>')
    .add(b'?')
    .add(b'\\')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

/// The characters a QUERY-STRING name or value is encoded away from: the delimiters of the
/// query itself, plus the ones RFC 3986 does not admit in a URI at all.
const QUERY_VALUE: &::percent_encoding::AsciiSet = &::percent_encoding::CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'%')
    .add(b'&')
    .add(b'+')
    .add(b'<')
    .add(b'=')
    .add(b'>')
    .add(b'?')
    .add(b'`');

/// Where one parameter of a tool call travels on the request it makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Location {
    /// A segment of the resource path, filling that path template's own expression.
    Path,
    /// One query-string parameter.
    Query,
    /// One request header.
    Header,
}

/// One parameter the api's definition declares for an operation.
#[derive(Debug, Clone)]
struct Parameter {
    /// The parameter's name, which is the member of the tool's input the call carries it
    /// in.
    name: String,
    /// Where it travels on the request.
    location: Location,
    /// Whether the definition declares it required, which is what the tool's `inputSchema`
    /// requires of a call.
    required: bool,
}

/// One tool a REST-API-stage target contributes to its gateway's MCP surface.
#[derive(Debug, Clone)]
pub(super) struct RestStageTool {
    /// `<targetName>___<operationId>`, the name the gateway reports and a caller calls.
    pub(super) qualified_name: String,
    /// The tool's `description`, for a tool an override describes; absent otherwise.
    pub(super) description: Option<String>,
    /// The api the tool's method belongs to, and the stage it is invoked on.
    rest_api_id: String,
    stage: String,
    /// The method's own verb, which is the verb a call makes.
    verb: String,
    /// The method's resource path, with its path template expressions still in place.
    resource_path: String,
    /// The parameters the api's definition declares for the operation, in the order a
    /// definition exports them: the path template's own first, then the method's declared
    /// request parameters.
    parameters: Vec<Parameter>,
}

impl RestStageTool {
    /// The tool's `inputSchema`: one string property per declared parameter, and the
    /// required ones listed in the order the definition declares them.
    pub(super) fn input_schema(&self) -> Value {
        let mut properties = Map::new();
        for parameter in &self.parameters {
            properties.insert(
                parameter.name.clone(),
                json!({"type": STRING_SCHEMA_TYPE}),
            );
        }
        let required: Vec<&str> = self
            .parameters
            .iter()
            .filter(|parameter| parameter.required)
            .map(|parameter| parameter.name.as_str())
            .collect();
        json!({
            "type": OBJECT_SCHEMA_TYPE,
            "properties": Value::Object(properties),
            "required": required,
        })
    }

    /// The members `arguments` leaves out of the ones this tool's schema REQUIRES, in the
    /// order the schema declares them.
    pub(super) fn missing_required(&self, arguments: &Value) -> Vec<String> {
        let carried = arguments.as_object();
        self.parameters
            .iter()
            .filter(|parameter| parameter.required)
            .filter(|parameter| {
                carried.is_none_or(|carried| !carried.contains_key(&parameter.name))
            })
            .map(|parameter| parameter.name.clone())
            .collect()
    }

    /// The request a call carrying `arguments` makes at the stage: the method's verb, the
    /// resource path with the path template filled, the declared query-string and header
    /// parameters, and every remaining member of the call as the JSON request body.
    pub(super) fn call(&self, arguments: &Value) -> StageCall {
        let carried = arguments.as_object().cloned().unwrap_or_default();
        let mut query: BTreeMap<String, String> = BTreeMap::new();
        let mut headers: BTreeMap<String, String> = BTreeMap::new();
        let mut path_values: BTreeMap<&str, String> = BTreeMap::new();
        let mut body = carried.clone();
        for parameter in &self.parameters {
            let Some(value) = carried.get(&parameter.name) else {
                continue;
            };
            // A parameter the definition declares is sent WHERE it declares it, so it is
            // not also part of the body.
            body.remove(&parameter.name);
            let rendered = text_of(value);
            match parameter.location {
                Location::Path => {
                    path_values.insert(parameter.name.as_str(), rendered);
                }
                Location::Query => {
                    query.insert(parameter.name.clone(), rendered);
                }
                Location::Header => {
                    headers.insert(parameter.name.clone(), rendered);
                }
            }
        }
        StageCall {
            rest_api_id: self.rest_api_id.clone(),
            stage: self.stage.clone(),
            verb: self.verb.clone(),
            path: filled_path(&self.resource_path, &path_values),
            query,
            headers,
            body: match body.is_empty() {
                true => Vec::new(),
                false => Value::Object(body).to_string().into_bytes(),
            },
        }
    }
}

/// The ONE request a `tools/call` on a REST-API-stage tool makes.
#[derive(Debug, Clone)]
pub(super) struct StageCall {
    rest_api_id: String,
    stage: String,
    verb: String,
    /// The resource path, with every path template expression filled from the call.
    path: String,
    query: BTreeMap<String, String>,
    headers: BTreeMap<String, String>,
    /// The JSON request body, empty for a call that carried nothing beside the parameters
    /// the method declares.
    body: Vec<u8>,
}

/// What one call at a stage came to.
#[derive(Debug)]
pub(super) enum StageAnswer {
    /// The stage ANSWERED, with the status and the body it answered — whether it served the
    /// call or refused it.
    Answered { status: u16, body: Vec<u8> },
    /// NOTHING answered: the request reached no endpoint, was not answered within the time
    /// one call is given, or could not be made at all.
    Unreached(String),
}

/// The tools the target `target_name` contributes, for a target configured over a REST API
/// stage.
///
/// Empty for a configuration whose api or stage this emulator holds nothing of, and for one
/// whose methods name no tool: nothing is listed that a call could not reach.
pub(super) async fn projected_tools(
    ctx: &OperationContext<'_>,
    region: &str,
    target_name: &str,
    configuration: &ApiGatewayTargetConfiguration,
) -> Vec<RestStageTool> {
    let api_id = configuration.rest_api_id.as_str();
    let stage = configuration.stage.as_str();
    if !stage_is_deployed(ctx, region, api_id, stage).await {
        return Vec::new();
    }
    let tool_configuration = &configuration.api_gateway_tool_configuration;
    let overrides = tool_configuration.tool_overrides.as_deref().unwrap_or(&[]);
    let mut tools = Vec::new();
    for method in discovered_methods(ctx, region, api_id).await {
        let overridden = overrides
            .iter()
            .find(|over| over.path == method.resource_path && matches_verb(&over.method, &method.verb));
        // A method an override names explicitly is exposed under that name; every other
        // method is exposed only where a filter selects it, and only under the name the
        // api's own definition gives it.
        let (tool_name, description) = match overridden {
            Some(over) => (over.name.clone(), over.description.clone()),
            None => {
                if !selects(&tool_configuration.tool_filters, &method.resource_path, &method.verb) {
                    continue;
                }
                match &method.operation_id {
                    Some(name) => (name.clone(), None),
                    None => continue,
                }
            }
        };
        if tool_name.is_empty() {
            continue;
        }
        tools.push(RestStageTool {
            qualified_name: crate::state::qualified_tool_name(target_name, &tool_name),
            description,
            rest_api_id: api_id.to_string(),
            stage: stage.to_string(),
            verb: method.verb.clone(),
            resource_path: method.resource_path.clone(),
            parameters: method.parameters,
        });
    }
    tools
}

/// Make the request `call` describes at the stage, as a session of `role_arn`, and report
/// what the stage answered.
pub(super) async fn invoke<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    region: &str,
    role_arn: &str,
    call: &StageCall,
) -> StageAnswer {
    use ::aws_smithy_runtime_api::client::http::HttpConnector as _;

    // The api and the stage are INTERPOLATED into the path the request is made at, so each
    // has to name ONE segment of it: a value that would climb out of the plane this call
    // addresses, or end the path rather than continue it, addresses no stage of this
    // emulator at all. (Every value that reaches here already named a stage API Gateway
    // confirmed, so nothing does; the request this call makes is the one that stage serves,
    // and never another path of whatever is serving it.)
    if !names_a_segment(&call.rest_api_id) || !names_a_segment(&call.stage) {
        return StageAnswer::Unreached(
            "the target names no api and stage to make a request to".to_string(),
        );
    }
    let uri = invoke_url(ctx.endpoint().as_str(), call);
    let mut builder = ::http::Request::builder()
        .method(call.verb.as_str())
        .uri(&uri);
    for (name, value) in &call.headers {
        builder = builder.header(name, value);
    }
    if !call.body.is_empty() {
        builder = builder.header(::http::header::CONTENT_TYPE, REQUEST_CONTENT_TYPE);
    }
    // The session of the gateway's role this one call is made with, where one can be
    // minted: the stage resolves the principal it speaks for and its own authorization
    // decides the call.
    let session = role_session(engine, ctx, role_arn);
    if let Some(session) = &session {
        builder = builder.header(SESSION_TOKEN_FIELD, &session.session_token);
    }
    let mut request = match builder.body(call.body.clone()) {
        Ok(request) => request,
        Err(error) => {
            forget_session(engine, ctx, session.as_ref());
            return StageAnswer::Unreached(format!("the call does not render a request ({error})"));
        }
    };
    // Signed under the name the invoke endpoint is reached by: a stage whose method is
    // authorized by IAM serves no unsigned request.
    let signed = match &session {
        Some(session) => {
            ::service_common::in_process_sigv4::sign_in_process_request_as(
                &mut request,
                EXECUTE_API_SIGNING_NAME,
                region,
                &session.access_key_id,
                &session.secret_access_key,
            )
            .await
        }
        // Nothing can be shown about the role, so the call carries the credential the
        // framework hands this emulator's handlers, which is what every other in-process
        // call between two of its services presents.
        None => {
            ::service_common::in_process_sigv4::sign_callback_request(
                &mut request,
                EXECUTE_API_SIGNING_NAME,
                region,
                ctx.callback(),
            )
            .await
        }
    };
    let answer = match signed {
        Err(error) => StageAnswer::Unreached(format!("the call could not be signed ({error})")),
        Ok(()) => {
            let (parts, payload) = request.into_parts();
            let request = ::http::Request::from_parts(
                parts,
                ::aws_smithy_types::body::SdkBody::from(::bytes::Bytes::from(payload)),
            );
            match ::aws_smithy_runtime_api::http::Request::try_from(request) {
                Err(error) => {
                    StageAnswer::Unreached(format!("the invoke url is not a request ({error})"))
                }
                Ok(request) => {
                    let dialled =
                        ::tokio::time::timeout(STAGE_TIMEOUT, ctx.callback().http_connector().call(request));
                    answered(dialled.await)
                }
            }
        }
    };
    // The session was minted for THIS call: it is forgotten on every path out of it, so a
    // credential nothing presents any more is valid nowhere.
    forget_session(engine, ctx, session.as_ref());
    answer
}

/// What the transport came back with, classified.
fn answered(
    dialled: Result<
        Result<::aws_smithy_runtime_api::http::Response, ::aws_smithy_runtime_api::client::result::ConnectorError>,
        ::tokio::time::error::Elapsed,
    >,
) -> StageAnswer {
    let Ok(dialled) = dialled else {
        return StageAnswer::Unreached(format!(
            "the stage did not answer within {} seconds",
            STAGE_TIMEOUT.as_secs()
        ));
    };
    let answer = match dialled {
        Ok(answer) => answer,
        Err(error) => {
            return StageAnswer::Unreached(format!(
                "the stage could not be reached ({})",
                ::aws_smithy_types::error::display::DisplayErrorContext(&error)
            ))
        }
    };
    let status = answer.status().as_u16();
    let body = answer.into_body().bytes().map(<[u8]>::to_vec).unwrap_or_default();
    // A refusal the TRANSPORT itself made is not an answer from the stage: this emulator
    // serves nothing at that invoke url.
    if ::service_common::in_process_refusal::is_transport_refusal(&body) {
        return StageAnswer::Unreached(
            "no endpoint answered: this emulator serves nothing at that invoke url".to_string(),
        );
    }
    StageAnswer::Answered { status, body }
}

/// WHERE one call goes: this emulator's own endpoint, the reserved prefix the data plane
/// serving deployed stages reads, then the api, the stage and the resource path.
///
/// AWS reaches a stage at `{api-id}.execute-api.{region}.amazonaws.com/{stage}/{path}`;
/// nothing resolves that host on the machine this emulator runs on, so the address a stage
/// is reached at HERE carries in the PATH what it cannot carry in the host.
fn invoke_url(endpoint: &str, call: &StageCall) -> String {
    let mut url = format!(
        "{}/{LOCAL_INVOKE_PREFIX}/{}/{}{}",
        endpoint.trim_end_matches('/'),
        call.rest_api_id,
        call.stage,
        call.path
    );
    if !call.query.is_empty() {
        let pairs: Vec<String> = call
            .query
            .iter()
            .map(|(name, value)| {
                format!("{}={}", encoded(name, QUERY_VALUE), encoded(value, QUERY_VALUE))
            })
            .collect();
        url.push('?');
        url.push_str(&pairs.join("&"));
    }
    url
}

/// Whether `value` names ONE segment of the path a call is made at.
///
/// A segment is a real segment: an EMPTY one, a `.` and a `..` name no place of their own —
/// the first two name the place they are in and the third the one above it — and neither
/// does one carrying a query or fragment mark, an escape, a separator or a backslash, which
/// would end the path or continue it somewhere else.
fn names_a_segment(value: &str) -> bool {
    !value.is_empty()
        && value != "."
        && value != ".."
        && !value.contains(['?', '#', '%', '\\', '/'])
}

/// One value as the component it travels in carries it: percent-encoded by the
/// `percent-encoding` crate under `set`, so a call's own value cannot end that component.
fn encoded(value: &str, set: &'static ::percent_encoding::AsciiSet) -> String {
    ::percent_encoding::utf8_percent_encode(value, set).to_string()
}

/// `resource_path` with every path template expression filled from `values`: `/pets/{petId}`
/// carrying `petId` becomes `/pets/<value>`.
///
/// An expression the call carried no value for is left as the path the api declares, so the
/// stage resolves the request against its own resources rather than against a segment this
/// module invented.
fn filled_path(resource_path: &str, values: &BTreeMap<&str, String>) -> String {
    let filled: Vec<String> = resource_path
        .split('/')
        .map(|segment| match template_parameter(segment) {
            Some(name) => match values.get(name) {
                Some(value) => encoded(value, PATH_VALUE),
                None => segment.to_string(),
            },
            None => segment.to_string(),
        })
        .collect();
    filled.join("/")
}

/// The parameter one path segment declares, for a segment that is a path template
/// expression: `{petId}` declares `petId`, and the greedy `{proxy+}` declares `proxy`.
fn template_parameter(segment: &str) -> Option<&str> {
    let name = segment
        .strip_prefix('{')?
        .strip_suffix('}')?
        .trim_end_matches('+');
    (!name.is_empty()).then_some(name)
}

/// A JSON argument as the string a request parameter carries: a string as it stands, and
/// every other value as its JSON text, so a number or a boolean travels as it was written.
fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Whether any filter selects the method at `resource_path` with the verb `verb`.
fn selects(
    filters: &[ApiGatewayToolFilter],
    resource_path: &str,
    verb: &str,
) -> bool {
    filters.iter().any(|filter| {
        path_matches(&filter.filter_path, resource_path)
            && filter.methods.iter().any(|method| matches_verb(method, verb))
    })
}

/// Whether a filter's `filterPath` matches `resource_path`: an exact path matches itself,
/// and a path ending in the wildcard matches every path under the one it names.
fn path_matches(filter_path: &str, resource_path: &str) -> bool {
    match filter_path.strip_suffix(WILDCARD_SUFFIX) {
        Some(prefix) => {
            resource_path == prefix
                || resource_path.starts_with(&format!("{prefix}/"))
        }
        None => filter_path == resource_path,
    }
}

/// Whether a configured verb names the method's verb. HTTP methods are case sensitive, and
/// both the filter's own value set (`RestApiMethod`) and a method's `httpMethod` are upper
/// case, so a value written in another case still names the verb it spells.
fn matches_verb(configured: &str, verb: &str) -> bool {
    configured.eq_ignore_ascii_case(verb)
}

/// One method of the api, as a projection reads it.
#[derive(Debug, Clone)]
struct DiscoveredMethod {
    /// The resource path the method is put on.
    resource_path: String,
    /// The method's verb.
    verb: String,
    /// The `operationId` the api's OpenAPI definition carries for it, which is the method's
    /// own `operationName`; `None` for a method that declares none.
    operation_id: Option<String>,
    /// The parameters the definition declares for the operation.
    parameters: Vec<Parameter>,
}

/// Whether API Gateway holds the stage `stage` of the api `rest_api_id`.
///
/// `GetStage` answers `NotFoundException` for a stage it holds none of. An answer that is
/// neither — this emulator failing to ask — leaves the stage unconfirmed, and a target whose
/// stage cannot be confirmed contributes no tool rather than tools nothing serves.
async fn stage_is_deployed(
    ctx: &OperationContext<'_>,
    region: &str,
    rest_api_id: &str,
    stage: &str,
) -> bool {
    let answered = apigateway_client(ctx, region)
        .get_stage()
        .rest_api_id(rest_api_id)
        .stage_name(stage)
        .send()
        .await;
    match answered {
        Ok(_) => true,
        Err(error) => {
            ::tracing::debug!(
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                "the stage a gateway target names was not confirmed by API Gateway"
            );
            false
        }
    }
}

/// Every method of the api `rest_api_id`, read from API Gateway's own control plane.
///
/// `GetResources` reports the api's resources, and `embed=methods` asks for each resource's
/// methods with it: "the request supports only retrieval of the embedded Method resources
/// this way" (`GetResources$embed`). The pages are followed, bounded by
/// [`MAX_RESOURCE_PAGES`].
async fn discovered_methods(
    ctx: &OperationContext<'_>,
    region: &str,
    rest_api_id: &str,
) -> Vec<DiscoveredMethod> {
    let client = apigateway_client(ctx, region);
    let mut discovered = Vec::new();
    let mut position: Option<String> = None;
    for _page in 0..MAX_RESOURCE_PAGES {
        let mut request = client
            .get_resources()
            .rest_api_id(rest_api_id)
            .embed("methods")
            .limit(RESOURCES_PER_PAGE);
        if let Some(position) = &position {
            request = request.position(position);
        }
        let answered = match request.send().await {
            Ok(answered) => answered,
            Err(error) => {
                ::tracing::debug!(
                    error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                    "the resources of the api a gateway target names were not read"
                );
                break;
            }
        };
        for resource in answered.items() {
            let Some(path) = resource.path() else {
                continue;
            };
            let Some(methods) = resource.resource_methods() else {
                continue;
            };
            for (verb, method) in methods {
                discovered.push(DiscoveredMethod {
                    resource_path: path.to_string(),
                    verb: verb.clone(),
                    operation_id: method
                        .operation_name()
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_string),
                    parameters: declared_parameters(path, method),
                });
            }
        }
        position = answered.position().map(str::to_string);
        if position.is_none() {
            break;
        }
    }
    // One order for one api, whatever order the pages reported the resources in.
    discovered.sort_by(|left, right| {
        (&left.resource_path, &left.verb).cmp(&(&right.resource_path, &right.verb))
    });
    discovered
}

/// The parameters the api's definition declares for one method: the ones the resource's own
/// path template declares, which are always required ("if the parameter location is 'path' …
/// its value MUST be true"), then the ones `requestParameters` declares, each with the
/// requirement it is declared with.
///
/// A `method.request.path.{name}` entry for a parameter the template already declares is
/// that same parameter, not a second one.
fn declared_parameters(path: &str, method: &::aws_sdk_apigateway::types::Method) -> Vec<Parameter> {
    let mut parameters: Vec<Parameter> = path
        .split('/')
        .filter_map(template_parameter)
        .map(|name| Parameter {
            name: name.to_string(),
            location: Location::Path,
            required: true,
        })
        .collect();
    let declared = method.request_parameters();
    // A map's order is not an order, so the declared parameters are read in name order:
    // one stored method renders one schema.
    let mut expressions: Vec<(&String, &bool)> = declared.into_iter().flatten().collect();
    expressions.sort_by(|left, right| left.0.cmp(right.0));
    for (expression, required) in expressions {
        let Some((location, name)) = request_parameter(expression) else {
            continue;
        };
        if parameters
            .iter()
            .any(|parameter| parameter.name == name && parameter.location == location)
        {
            continue;
        }
        parameters.push(Parameter {
            name: name.to_string(),
            location,
            required: *required || location == Location::Path,
        });
    }
    parameters
}

/// A `method.request.{location}.{name}` mapping expression as the location and the name it
/// names; `None` for a key outside that documented form.
fn request_parameter(expression: &str) -> Option<(Location, &str)> {
    let rest = expression.strip_prefix(REQUEST_PARAMETER_PREFIX)?;
    for (segment, location) in [
        (QUERYSTRING_LOCATION, Location::Query),
        (PATH_LOCATION, Location::Path),
        (HEADER_LOCATION, Location::Header),
    ] {
        if let Some(name) = rest.strip_prefix(segment).filter(|name| !name.is_empty()) {
            return Some((location, name));
        }
    }
    None
}

/// An API Gateway control-plane client over the in-process callback into this same
/// emulator, at that service's endpoint in `region`.
///
/// The endpoint URL is only the address the callback's transport routes on IN PROCESS. The
/// transport being in process is also why there is nothing to retry, time out or watch for a
/// stalled stream, and the same goes for caching the identity.
fn apigateway_client(
    ctx: &OperationContext<'_>,
    region: &str,
) -> ::aws_sdk_apigateway::Client {
    let config = ::aws_sdk_apigateway::Config::builder()
        .behavior_version(::aws_sdk_apigateway::config::BehaviorVersion::latest())
        .http_client(ctx.callback().http_client())
        .credentials_provider(ctx.callback().aws_credentials_provider())
        .region(::aws_sdk_apigateway::config::Region::new(region.to_string()))
        .endpoint_url(format!("https://{APIGATEWAY_HOST_PREFIX}.{region}.amazonaws.com"))
        .retry_config(::aws_sdk_apigateway::config::retry::RetryConfig::disabled())
        .timeout_config(::aws_sdk_apigateway::config::timeout::TimeoutConfig::disabled())
        .identity_cache(::aws_sdk_apigateway::config::IdentityCache::no_cache())
        .stalled_stream_protection(
            ::aws_sdk_apigateway::config::StalledStreamProtectionConfig::disabled(),
        )
        .build();
    ::aws_sdk_apigateway::Client::from_conf(config)
}

/// The credential ONE call of a target is made with: a session of the gateway's role.
///
/// `None` where nothing can be shown about that role — this emulator holds no IAM record of
/// it, there is no token service to mint a session with, or the mint is refused — which
/// leaves the call signed with the credential the framework hands this emulator's handlers.
/// Refusing a call on a role this emulator knows nothing about would deny calls AWS permits.
///
/// Nothing here constructs an access key id, a secret or a session token, and none of them is
/// ever reported to a caller, written to a file or logged.
fn role_session<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    role_arn: &str,
) -> Option<RoleSession> {
    let parsed = ::service_common::arn::parse(role_arn)?;
    let account = parsed.account.to_string();
    let (role_arn, role_id, max_session_duration) = {
        let iam = ::service_com_amazonaws_iam_awsidentitymanagementv20100508::state::service_state(
            engine,
        )?;
        let held = iam.lock();
        let role = held.roles.values().find(|role| role.arn == role_arn)?;
        (
            role.arn.clone(),
            role.role_id.clone(),
            role.max_session_duration
                .filter(|duration| MAX_SESSION_DURATION_RANGE.contains(duration))
                .unwrap_or(SESSION_SECONDS),
        )
    };
    let registry = sts_store::service_state(engine)?;
    let identity = sts_store::Identity {
        user_id: format!("{role_id}:{ROLE_SESSION_NAME}"),
        account,
        // The session ARN the called service resolves and a refusal of the call names,
        // shaped by the tree's one reading of an assumed-role session's principal.
        arn: ::service_common::iam_role::assumed_role_session_arn(&role_arn, ROLE_SESSION_NAME),
    };
    let request = sts_store::NewSession {
        role_arn: Some(role_arn),
        role_id: Some(role_id),
        ..sts_store::NewSession::new(
            identity,
            sts_store::SessionKind::AssumedRole,
            SESSION_SECONDS.min(max_session_duration),
        )
    };
    let minted = sts_store::mint_role_session(
        engine,
        ctx.credential_store(),
        &registry,
        SystemTime::now(),
        request,
    )
    .ok()?;
    Some(RoleSession {
        access_key_id: minted.credentials.access_key_id,
        secret_access_key: minted.credentials.secret_access_key,
        session_token: minted.credentials.session_token,
    })
}

/// Forget the session one call was minted, in both stores that held it: the credential store
/// (so a request presenting it no longer verifies) and the token service's own registry (so
/// it names no identity either).
fn forget_session<Eng: Send + Sync + 'static>(
    engine: &Eng,
    ctx: &OperationContext<'_>,
    session: Option<&RoleSession>,
) {
    let Some(session) = session else {
        return;
    };
    sts_store::forget_audited_session(engine, &session.access_key_id);
    match sts_store::service_state(engine) {
        Some(registry) => registry
            .lock()
            .discard(&session.access_key_id, ctx.credential_store()),
        None => {
            let _ = ctx.credential_store().delete(&session.access_key_id);
        }
    }
}

/// The credential one signed call presents, and the session it speaks for.
///
/// Its `Debug` form carries no secret: the id names the credential, which is what an answer
/// to the call is read back by.
#[derive(Clone)]
struct RoleSession {
    access_key_id: String,
    secret_access_key: String,
    session_token: String,
}

impl ::std::fmt::Debug for RoleSession {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("RoleSession")
            .field("access_key_id", &self.access_key_id)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A filter over `filter_path` admitting `methods`.
    fn filter(filter_path: &str, methods: &[&str]) -> ApiGatewayToolFilter {
        ApiGatewayToolFilter {
            filter_path: filter_path.to_string(),
            methods: methods.iter().map(|verb| (*verb).to_string()).collect(),
        }
    }

    /// RULE: a filter selects a method when its `filterPath` names that method's resource
    /// path — exactly, or by the wildcard that names every path under one — and its
    /// `methods` name that method's verb.
    #[test]
    fn a_filter_selects_the_paths_it_names_and_the_verbs_it_admits() {
        let filters = vec![
            filter("/inventory", &["GET", "POST"]),
            filter("/orders/*", &["GET"]),
        ];
        // (case, the resource path, the verb, selected)
        //
        // The rows differ along what the rule generalises over: the path form (exact,
        // wildcard, the path a wildcard is written about, a deeper path under it, a path
        // outside every filter, a path whose own prefix is a filter's path), the verb (one
        // the filter admits, one it does not, the same verb in another case) and which
        // filter of the list matched.
        let rows: Vec<(&str, &str, &str, bool)> = vec![
            ("an exact path and an admitted verb", "/inventory", "GET", true),
            ("an exact path and its other admitted verb", "/inventory", "POST", true),
            ("an exact path and a verb no filter admits", "/inventory", "DELETE", false),
            ("a verb written in another case", "/inventory", "get", true),
            ("a path under a wildcard filter", "/orders/open", "GET", true),
            ("a deeper path under it", "/orders/open/today", "GET", true),
            ("the path the wildcard is written about", "/orders", "GET", true),
            ("a path under the wildcard, with a verb it does not admit", "/orders/open", "POST", false),
            ("a path no filter names", "/pets", "GET", false),
            ("a path whose prefix is an exact filter's path", "/inventoryx", "GET", false),
            ("a path extending an exact filter's path", "/inventory/parts", "GET", false),
        ];
        for (case, path, verb, expected) in rows {
            let actual = selects(&filters, path, verb);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected selects({path:?}, {verb:?}) to be {expected}, got \
                 {actual}"
            );
        }
    }

    /// RULE: a tool's input is the parameters the api's definition declares for the
    /// operation — the resource path template's own, always required, and the method's
    /// declared request parameters with the requirement each carries — and a call sends each
    /// of them where the definition declares it, with everything else as the request body.
    #[test]
    fn a_call_sends_each_declared_parameter_where_the_definition_declares_it() {
        let tool = RestStageTool {
            qualified_name: "inventory___listInventory".to_string(),
            description: None,
            rest_api_id: "abc1230000".to_string(),
            stage: "live".to_string(),
            verb: "POST".to_string(),
            resource_path: "/items/{itemId}/parts".to_string(),
            parameters: vec![
                Parameter {
                    name: "itemId".to_string(),
                    location: Location::Path,
                    required: true,
                },
                Parameter {
                    name: "page".to_string(),
                    location: Location::Query,
                    required: false,
                },
                Parameter {
                    name: "x-trace".to_string(),
                    location: Location::Header,
                    required: true,
                },
            ],
        };
        assert_eq!(
            tool.input_schema(),
            json!({
                "type": "object",
                "properties": {
                    "itemId": {"type": "string"},
                    "page": {"type": "string"},
                    "x-trace": {"type": "string"},
                },
                "required": ["itemId", "x-trace"],
            }),
            "case \"the declared parameters\": got {}",
            tool.input_schema()
        );

        // (case, the arguments, the missing required members, the path, the query, the body)
        type Row<'r> = (&'r str, Value, Vec<&'r str>, &'r str, &'r str, &'r str);
        let rows: Vec<Row<'_>> = vec![
            (
                "every parameter carried, and nothing else",
                json!({"itemId": "7", "page": "2", "x-trace": "t"}),
                Vec::new(),
                "/items/7/parts",
                "page=2",
                "",
            ),
            (
                "a member the definition does not declare, which is the body",
                json!({"itemId": "7", "x-trace": "t", "note": "hi"}),
                Vec::new(),
                "/items/7/parts",
                "",
                r#"{"note":"hi"}"#,
            ),
            (
                "a required member left out",
                json!({"itemId": "7"}),
                vec!["x-trace"],
                "/items/7/parts",
                "",
                "",
            ),
            (
                "no arguments at all",
                json!({}),
                vec!["itemId", "x-trace"],
                "/items/{itemId}/parts",
                "",
                "",
            ),
            (
                "a value that is not a string, written as it stands",
                json!({"itemId": 7, "page": 2, "x-trace": "t"}),
                Vec::new(),
                "/items/7/parts",
                "page=2",
                "",
            ),
            (
                "a path value carrying a character a path segment cannot",
                json!({"itemId": "a/b", "x-trace": "t"}),
                Vec::new(),
                "/items/a%2Fb/parts",
                "",
                "",
            ),
        ];
        for (case, arguments, missing, path, query, body) in rows {
            let reported = tool.missing_required(&arguments);
            assert_eq!(
                reported, missing,
                "case {case:?}: expected the missing members {missing:?}, got {reported:?}"
            );
            let call = tool.call(&arguments);
            assert_eq!(
                call.path, path,
                "case {case:?}: expected the path {path:?}, got {:?}",
                call.path
            );
            let rendered: Vec<String> = call
                .query
                .iter()
                .map(|(name, value)| format!("{name}={value}"))
                .collect();
            assert_eq!(
                rendered.join("&"),
                query,
                "case {case:?}: expected the query {query:?}, got {:?}",
                rendered.join("&")
            );
            assert_eq!(
                String::from_utf8_lossy(&call.body),
                body,
                "case {case:?}: expected the body {body:?}, got {:?}",
                String::from_utf8_lossy(&call.body)
            );
            // The header parameter travels as a header and never in the body or the query.
            assert_eq!(
                call.headers.get("x-trace").map(String::as_str),
                arguments.get("x-trace").and_then(Value::as_str),
                "case {case:?}: expected the header parameter on the request, got {:?}",
                call.headers
            );
        }
    }

    /// RULE: a call is addressed to the stage's invoke endpoint on this emulator's own
    /// endpoint — the reserved prefix, the api, the stage, then the resource path.
    #[test]
    fn a_call_is_addressed_to_the_stages_invoke_endpoint() {
        let call = |path: &str, query: BTreeMap<String, String>| StageCall {
            rest_api_id: "abc1230000".to_string(),
            stage: "live".to_string(),
            verb: "GET".to_string(),
            path: path.to_string(),
            query,
            headers: BTreeMap::new(),
            body: Vec::new(),
        };
        let pair = |name: &str, value: &str| {
            BTreeMap::from([(name.to_string(), value.to_string())])
        };
        // The rows differ along the endpoint's own spelling and what the call carries.
        let rows: Vec<(&str, &str, StageCall, &str)> = vec![
            (
                "a resource path and no query",
                "https://127.0.0.1:9297",
                call("/items", BTreeMap::new()),
                "https://127.0.0.1:9297/_aws/execute-api/abc1230000/live/items",
            ),
            (
                "an endpoint written with a trailing separator",
                "https://127.0.0.1:9297/",
                call("/items", BTreeMap::new()),
                "https://127.0.0.1:9297/_aws/execute-api/abc1230000/live/items",
            ),
            (
                "the stage's own root",
                "https://emulator.invalid",
                call("", BTreeMap::new()),
                "https://emulator.invalid/_aws/execute-api/abc1230000/live",
            ),
            (
                "a query parameter",
                "https://emulator.invalid",
                call("/items", pair("page", "2")),
                "https://emulator.invalid/_aws/execute-api/abc1230000/live/items?page=2",
            ),
            (
                "a query value carrying a character the component cannot",
                "https://emulator.invalid",
                call("/items", pair("q", "a b&c=d")),
                "https://emulator.invalid/_aws/execute-api/abc1230000/live/items?q=a%20b%26c%3Dd",
            ),
        ];
        for (case, endpoint, call, expected) in rows {
            let actual = invoke_url(endpoint, &call);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }

        // The api and the stage are interpolated into that path, so each has to name one
        // segment of it. The rows differ along what the value would do to the path.
        let segments: Vec<(&str, &str, bool)> = vec![
            ("an api id", "abc1230000", true),
            ("a stage name carrying a dash", "live-2", true),
            ("an empty value", "", false),
            ("the place the path is in", ".", false),
            ("the place above it", "..", false),
            ("a value carrying a separator", "a/b", false),
            ("a value carrying an escape", "a%2fb", false),
            ("a value carrying a query mark", "a?b", false),
            ("a value carrying a fragment mark", "a#b", false),
            ("a value carrying a backslash", "a\\b", false),
        ];
        for (case, value, expected) in segments {
            let actual = names_a_segment(value);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected names_a_segment({value:?}) to be {expected}, got \
                 {actual}"
            );
        }
    }
}
