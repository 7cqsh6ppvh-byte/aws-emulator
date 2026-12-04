// SPDX-License-Identifier: CC0-1.0

//! What EventBridge SENDS when it invokes an API destination: the credentials
//! the connection holds, and the parameters the connection and the rule's
//! target each contribute to the request.
//!
//! "A connection defines the authorization type and credentials to use for
//! authorization with an API destination HTTP endpoint" (`CreateConnection`),
//! and both the connection and the target may carry header, query-string and
//! body parameters of their own (`ConnectionHttpParameters`,
//! `Target$HttpParameters`). The rule: the invocation carries the headers
//! EventBridge adds itself ([`API_DESTINATION_DEFAULT_HEADERS`], of which
//! [`API_DESTINATION_FIXED_HEADERS`] are not a caller's to replace), the
//! connection's authorization, then both sets of parameters merged, and the
//! CONNECTION's value wins where the two name the same key — the connection is
//! what authorizes the call, so a target cannot override what it sends.
//!
//! One field is this EMULATOR's own rather than EventBridge's: a request made
//! here travels the emulator's shared transport, which classifies every request
//! it carries by the fields a browser sets to say which site sent it, so a
//! request that carries one of those fields states, beside it, that no site
//! initiated it ([`fetch_metadata_header`]) — which is what a request one
//! service of this emulator makes to another is. Without it the invocation
//! would be turned away before the endpoint was reached, and the event lost
//! rather than delivered.

use ::std::collections::BTreeMap;

use crate::ops::types::HttpParameters;

use super::*;

/// An `ApiKeyAuthParameters` credential: the header name EventBridge sends the
/// key in, and the key itself.
#[derive(Clone)]
pub struct ApiKeyCredential {
    pub name: String,
    pub value: String,
}

/// A `BasicAuthParameters` credential: the user name and the password the
/// `Authorization: Basic` header is built from.
#[derive(Clone)]
pub struct BasicCredential {
    pub username: String,
    pub password: String,
}

/// Every credential type below renders as WHAT it is and never as what it
/// holds, so no formatting of a connection — a log line, a trace field, a
/// panic message — can put a credential anywhere but in the request it
/// authorizes. The non-secret half of each parameter block is what a read
/// reports ([`ConnectionRecord::auth_parameters`]), and that is where to look
/// for a value.
impl ::std::fmt::Debug for ApiKeyCredential {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("ApiKeyCredential")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

impl ::std::fmt::Debug for BasicCredential {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("BasicCredential")
            .finish_non_exhaustive()
    }
}

/// The credential half of a connection's authorization parameters — what AWS
/// keeps in the secret `SecretArn` names.
///
/// It is held beside the half a read may report
/// ([`ConnectionRecord::auth_parameters`], which carries a user name, an API key
/// NAME and a client id and never a password, key value or client secret)
/// because an INVOCATION has to carry it: EventBridge sends the connection's
/// credentials and its `InvocationHttpParameters` with every request it makes to
/// a destination. No operation of this service reports it: `DescribeConnection`
/// and `ListConnections` serialize the reported half only, and nothing reads
/// this back out over the wire.
#[derive(Clone, Default)]
pub struct ConnectionSecret {
    /// The API key the invocation carries, for an `API_KEY` connection.
    pub api_key: Option<ApiKeyCredential>,
    /// The credentials the `Authorization: Basic` header is built from, for a
    /// `BASIC` connection.
    pub basic: Option<BasicCredential>,
    /// The client credentials the token request is made with, for an
    /// `OAUTH_CLIENT_CREDENTIALS` connection ([`super::oauth`]). They are not
    /// themselves an authorization an invocation can carry — they are exchanged
    /// for one.
    pub oauth: Option<super::oauth::OAuthCredential>,
    /// The access token the connection's last client-credentials exchange
    /// issued, which is what an invocation through an OAuth connection carries
    /// ([`ConnectionSecret::authorization_header`]) — `None` for a connection
    /// that holds none, which is a connection no invocation is authorized
    /// through.
    pub oauth_token: Option<String>,
    /// `InvocationHttpParameters` as the request gave them, the values it
    /// flagged secret included: "additional parameters for the connection that
    /// are passed through with every invocation to the HTTP endpoint".
    pub invocation_http_parameters: Option<ConnectionHttpParameters>,
}

/// Which credentials this secret holds, and never one of their values — the
/// reason the credential types above render the same way.
impl ::std::fmt::Debug for ConnectionSecret {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("ConnectionSecret")
            .field("api_key", &self.api_key)
            .field("basic", &self.basic)
            .field("oauth", &self.oauth)
            .field(
                "oauth_token",
                &self
                    .oauth_token
                    .as_ref()
                    .map(|_| "<the token the exchange issued>"),
            )
            .field(
                "invocation_http_parameters",
                &self
                    .invocation_http_parameters
                    .as_ref()
                    .map(|_| "<the parameters the invocation carries>"),
            )
            .finish()
    }
}

impl ConnectionSecret {
    /// The authorization header an invocation through this connection carries,
    /// or `None` for a connection that holds no credential to send: one of an
    /// `OAUTH_CLIENT_CREDENTIALS` type whose exchange issued no token, and one
    /// `DeauthorizeConnection` stripped.
    ///
    /// "API_KEY ... BASIC": an api-key connection sends its key under the
    /// header NAME the connection names, and a basic connection sends the
    /// standard `Authorization: Basic <base64(user:password)>` the HTTP basic
    /// scheme defines (RFC 7617), encoded by the `base64` crate rather than by
    /// hand. An OAuth connection sends the token its client-credentials grant
    /// was exchanged for, under the bearer scheme (RFC 6750 §2.1) — the
    /// credentials themselves are never sent to the destination.
    pub fn authorization_header(&self) -> Option<(String, String)> {
        use ::base64::Engine as _;

        if let Some(key) = self.api_key.as_ref() {
            return Some((key.name.clone(), key.value.clone()));
        }
        if let Some(token) = self.oauth_token.as_ref() {
            return Some((
                ::http::header::AUTHORIZATION.to_string(),
                format!("{} {token}", super::oauth::BEARER_SCHEME),
            ));
        }
        let basic = self.basic.as_ref()?;
        let credentials = ::base64::engine::general_purpose::STANDARD
            .encode(format!("{}:{}", basic.username, basic.password));
        Some((
            ::http::header::AUTHORIZATION.to_string(),
            format!("Basic {credentials}"),
        ))
    }
}

/// The HTTP request ONE invocation of an API destination is made as: where it
/// goes, what it carries in its headers, and its body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    /// The destination's `InvocationEndpoint` with its path wildcards filled
    /// and the merged query-string parameters on it.
    pub uri: String,
    /// The headers the request carries, in name order — the connection's
    /// authorization among them.
    pub headers: Vec<(String, String)>,
    /// The body the request carries: the event, with the connection's body
    /// parameters merged in.
    pub body: String,
}

/// The headers EventBridge adds to an API destination invocation ITSELF, beside
/// the connection's authorization and both sides' parameters.
///
/// They are the set AWS publishes for an api-destination request: the content
/// type and the user agent it identifies itself by, the single-megabyte `Range`
/// it reads an endpoint's answer within (`bytes=0-1048575`, one byte short of
/// 1 MiB), and the content codings it accepts. Written with every request,
/// whatever a destination, a connection or a target holds, so the contract an
/// endpoint reads them as is the same for every invocation this service makes.
///
/// Two more headers of that set are not constants and so are not here: the
/// length of the entity a request carries ([`CONTENT_LENGTH`]) and the authority
/// it is addressed to ([`HOST`]), each read off the request once it is built.
///
/// Held in lower case, because a header name is case-insensitive (RFC 9110) and
/// that is the one key every header of an invocation is merged under
/// ([`header_name`]).
pub const API_DESTINATION_DEFAULT_HEADERS: [(&str, &str); 4] = [
    ("content-type", "application/json; charset=utf-8"),
    ("user-agent", "Amazon/EventBridge/ApiDestinations"),
    ("range", "bytes=0-1048575"),
    ("accept-encoding", "gzip,deflate"),
];

/// The headers of [`API_DESTINATION_DEFAULT_HEADERS`] that are EventBridge's OWN
/// and are not a target's or a connection's to replace: the user agent the
/// invocation is identified by and the range its answer is read within. A
/// parameter naming one of them does not change what the request carries — every
/// other header of the set is a default a parameter replaces.
pub const API_DESTINATION_FIXED_HEADERS: [&str; 2] = ["user-agent", "range"];

/// The header stating the length of the entity an invocation carries, which is
/// the body's own length and nothing a parameter may name: a declared length
/// that is not the body's is a request no endpoint can read.
const CONTENT_LENGTH: &str = "content-length";

/// The header naming the authority an invocation is ADDRESSED to, which is the
/// endpoint's own and nothing a parameter may name either: a request states the
/// authority it asked for, so an endpoint serving several names knows which of
/// them it was reached by.
const HOST: &str = "host";

/// Whether `name` is a header a BROWSER sets to say which site a request came
/// from.
///
/// They are the two fields every request this emulator serves is classified by
/// before any endpoint sees it, so that a web page a developer visits cannot
/// drive the emulator. A request this service makes on an account's behalf
/// travels that same transport and is NOT such a request, so when a parameter
/// has it carry one of these fields it states the other one as well
/// ([`fetch_metadata_of_this_service`]) — otherwise the invocation would be
/// turned away before the endpoint it is addressed to was reached, which loses
/// the event instead of delivering it.
pub fn is_browser_set_header(name: &str) -> bool {
    [FETCH_SITE, "origin"]
        .iter()
        .any(|browser_set| name.eq_ignore_ascii_case(browser_set))
}

/// The field a request states its own fetch metadata in, and what this service's
/// own requests state in it: that no site initiated the request, which is what a
/// request one service of this emulator makes to another is.
const FETCH_SITE: &str = "sec-fetch-site";
/// See [`FETCH_SITE`].
const INITIATED_BY_NO_SITE: &str = "none";

/// Whether `name` is the field a request states its own fetch metadata in. It is
/// this emulator's own and not a caller's: a parameter naming it does not change
/// what a request states about who made it
/// ([`fetch_metadata_header`]).
pub fn is_fetch_metadata_header(name: &str) -> bool {
    name.eq_ignore_ascii_case(FETCH_SITE)
}

/// What a request this service makes states about who made it, for a caller
/// building its own header list: the field and the value to write when the
/// request carries a browser-set field at all, and `None` otherwise — so a
/// request of any other shape carries exactly the headers it was configured
/// with and nothing besides.
pub fn fetch_metadata_header<'a>(
    carried: impl IntoIterator<Item = &'a str>,
) -> Option<(&'static str, &'static str)> {
    carried
        .into_iter()
        .any(is_browser_set_header)
        .then_some((FETCH_SITE, INITIATED_BY_NO_SITE))
}

/// State, among `headers`, that this service made the request, as
/// [`fetch_metadata_header`] decides.
fn fetch_metadata_of_this_service(headers: &mut BTreeMap<String, String>) {
    let carried: Vec<String> = headers.keys().cloned().collect();
    if let Some((field, value)) =
        fetch_metadata_header(carried.iter().map(String::as_str))
    {
        headers.insert(header_name(field), value.to_string());
    }
}

/// Record `name: value` as one header of an invocation, under the one key a
/// header name is merged by — unless it is the field a request states its own
/// fetch metadata in, which is this emulator's own and not a caller's
/// ([`is_fetch_metadata_header`]).
fn record_header(headers: &mut BTreeMap<String, String>, name: &str, value: &str) {
    if is_fetch_metadata_header(name) {
        return;
    }
    headers.insert(header_name(name), value.to_string());
}

/// Build the invocation of the destination at `endpoint`, carrying `body`.
///
/// The rule: the destination's `InvocationEndpoint` may hold `*` wildcards in
/// its PATH, which the target's `HttpParameters$PathParameterValues` fill in
/// order; the target's and the connection's `QueryStringParameters` and
/// `HeaderParameters` are both sent, and the connection's value wins where both
/// name one key; the connection's `BodyParameters` are added to the JSON body;
/// and the connection's authorization header is sent with every request
/// ([`ConnectionSecret::authorization_header`]).
///
/// A header name is matched case-INSENSITIVELY, because an HTTP header name is
/// (RFC 9110): one side spelling a header `X-Shared` and the other `x-shared`
/// have named ONE header, so the connection's value wins there too and the
/// request carries that header once. The headers EventBridge adds itself
/// ([`API_DESTINATION_DEFAULT_HEADERS`]) are written first, as the defaults the
/// merge replaces, and the two of them that are EventBridge's own
/// ([`API_DESTINATION_FIXED_HEADERS`]) are written again last, so no parameter
/// and no credential header name changes what the invocation is identified by —
/// as are the length of the entity it carries, the authority it is addressed to
/// and, for a request carrying a browser-set field, what it states about who
/// made it ([`fetch_metadata_of_this_service`]).
///
/// Nothing here is specific to one destination or one target: a target carrying
/// no `HttpParameters` contributes none, and a connection holding no
/// `InvocationHttpParameters` contributes none.
pub fn api_destination_invocation(
    endpoint: &str,
    secret: &ConnectionSecret,
    target: Option<&HttpParameters>,
    body: &str,
) -> Invocation {
    let connection = secret.invocation_http_parameters.as_ref();
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    let mut query: BTreeMap<String, String> = BTreeMap::new();
    // The headers of the request itself, which a parameter of either side may
    // name and thereby replace — except the ones written again below.
    for (name, value) in API_DESTINATION_DEFAULT_HEADERS {
        headers.insert(header_name(name), value.to_string());
    }
    // The target's parameters next, so the connection's overwrite them: the
    // connection authorizes the call, so what it sends is not overridden.
    if let Some(target) = target {
        for (key, value) in target.header_parameters.iter().flatten() {
            record_header(&mut headers, key, value);
        }
        for (key, value) in target.query_string_parameters.iter().flatten() {
            query.insert(key.clone(), value.clone());
        }
    }
    for parameter in connection
        .and_then(|parameters| parameters.header_parameters.as_ref())
        .into_iter()
        .flatten()
    {
        if let (Some(key), Some(value)) = (parameter.key.as_ref(), parameter.value.as_ref()) {
            record_header(&mut headers, key, value);
        }
    }
    for parameter in connection
        .and_then(|parameters| parameters.query_string_parameters.as_ref())
        .into_iter()
        .flatten()
    {
        if let (Some(key), Some(value)) = (parameter.key.as_ref(), parameter.value.as_ref()) {
            query.insert(key.clone(), value.clone());
        }
    }
    // The authorization is the connection's own and is not a parameter either
    // side may name: it is written after both sets of parameters.
    if let Some((name, value)) = secret.authorization_header() {
        record_header(&mut headers, &name, &value);
    }
    // EventBridge's own headers, written last: whatever a parameter of either
    // side or a credential header named, the request is identified as this
    // service's and its answer is read within the same bounded range.
    for (name, value) in API_DESTINATION_DEFAULT_HEADERS
        .iter()
        .filter(|(name, _)| API_DESTINATION_FIXED_HEADERS.contains(name))
    {
        headers.insert(header_name(name), (*value).to_string());
    }
    fetch_metadata_of_this_service(&mut headers);

    let path_values: Vec<String> = target
        .and_then(|parameters| parameters.path_parameter_values.clone())
        .unwrap_or_default();
    let uri = with_query_parameters(&filled_path(endpoint, &path_values), &query);
    let carried = with_body_parameters(
        body,
        connection.and_then(|parameters| parameters.body_parameters.as_ref()),
    );
    // The length of the entity the request ends up carrying and the authority it
    // ends up addressed to, both read off the request itself once it is built.
    headers.insert(CONTENT_LENGTH.to_string(), carried.len().to_string());
    if let Some(authority) = authority_of(&uri) {
        headers.insert(HOST.to_string(), authority);
    }
    Invocation {
        uri,
        headers: headers.into_iter().collect(),
        body: carried,
    }
}

/// The authority `uri` ADDRESSES, as the request states it — and `None` for a
/// stored endpoint that names no authority at all, which addresses nothing.
///
/// The tree's shared reading of that question
/// ([`::service_common::data_plane_addressing::stated_authority_of_url`]), which
/// every service making a hop to an endpoint of its own configuration states its
/// authority by, so this service writes no second rule for it: the endpoint's
/// host together with the port it declares, minus the userinfo and minus a port
/// that is its scheme's own default. What the field names is the endpoint the
/// request asked for, so an endpoint that dispatches on it — virtual hosting,
/// one front door multiplexing several endpoints — can route the request, and a
/// receiver verifying a signature computed over it reads the value the caller
/// wrote.
fn authority_of(uri: &str) -> Option<String> {
    ::service_common::data_plane_addressing::stated_authority_of_url(uri)
}

/// `name` as one header name among the others: lower case, because an HTTP
/// header name is case-insensitive (RFC 9110), so two spellings of one name are
/// one key of the merge and the request carries that header once.
fn header_name(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// `parameters` with every value that NAMES A PLACE IN THE EVENT replaced by
/// what the event carries there.
///
/// `HttpParameters` are "the parameters needed for you to contribute to the HTTP
/// request" of the two target kinds that are HTTP endpoints — an API Gateway REST
/// API and one of this service's own API destinations — and a value of one may be
/// written as a JSON path into the event rather than as a constant, which is what
/// lets one rule address a different path, header or query value per event. So a
/// value rooted at the event ([`names_a_place`]) stands for what the event carries
/// at that place, read by this service's ONE path reader
/// ([`super::input_transform::selection`]), and every other value is contributed
/// exactly as the target stored it.
///
/// A path that selects no place of this event contributes the EMPTY STRING, which
/// is what a placeholder of an `InputTransformer` whose path selects nothing
/// renders as ([`super::input_transform::render`]), and a path that reader does
/// not evaluate is left as written rather than guessed at.
pub fn resolved_http_parameters(
    parameters: &HttpParameters,
    event: &::serde_json::Value,
) -> HttpParameters {
    let resolve = |value: &String| match names_a_place(value) {
        false => value.clone(),
        true => match super::input_transform::selection(value, event) {
            Ok(super::input_transform::Selection::Value(
                ::serde_json::Value::String(text),
            )) => text,
            Ok(super::input_transform::Selection::Value(selected)) => selected.to_string(),
            Ok(super::input_transform::Selection::Nothing) => String::new(),
            Err(_) => value.clone(),
        },
    };
    HttpParameters {
        path_parameter_values: parameters
            .path_parameter_values
            .as_ref()
            .map(|values| values.iter().map(resolve).collect()),
        header_parameters: parameters.header_parameters.as_ref().map(|entries| {
            entries
                .iter()
                .map(|(key, value)| (key.clone(), resolve(value)))
                .collect()
        }),
        query_string_parameters: parameters
            .query_string_parameters
            .as_ref()
            .map(|entries| {
                entries
                    .iter()
                    .map(|(key, value)| (key.clone(), resolve(value)))
                    .collect()
            }),
    }
}

/// Whether `value` names a place in the event rather than standing for itself:
/// the JSON-path form this service reads a target's paths in, "rooted at the
/// event" and written in dot notation (`$.detail.id`).
fn names_a_place(value: &str) -> bool {
    value.starts_with("$.")
}

/// `endpoint` with each `*` of its PATH replaced, in order, by the next of
/// `values`.
///
/// "The path parameter values to be used to populate API Gateway REST API or
/// EventBridge ApiDestination path wildcards ('*')"
/// (`HttpParameters$PathParameterValues`): a wildcard with no value left for it
/// is left as it stands, because nothing says what it stands for, and a value
/// with no wildcard left to fill is not appended to the path.
///
/// A value fills the ONE place its wildcard holds, so it travels as one path
/// segment: the characters that would take the request somewhere else — the path
/// separator, the query and fragment marks, the escape itself and anything a URI
/// may not carry — are percent-encoded ([`PATH_VALUE`]), which is what keeps a
/// supplied value from addressing a path the target does not name.
///
/// Both target kinds the member serves fill their wildcards here — a
/// destination's stored `InvocationEndpoint` and the resource path of a REST
/// API stage target's ARN — so one value fills one wildcard the same way
/// whichever of them is being invoked.
pub fn filled_path(endpoint: &str, values: &[String]) -> String {
    // The query and fragment are not the path: a `*` in either is not a path
    // wildcard.
    let (path, rest) = match endpoint.find(['?', '#']) {
        Some(at) => endpoint.split_at(at),
        None => (endpoint, ""),
    };
    let mut filled = String::with_capacity(path.len());
    let mut values = values.iter();
    let mut segments = path.split('*').peekable();
    while let Some(segment) = segments.next() {
        filled.push_str(segment);
        // A segment that is not the last is followed by a wildcard.
        if segments.peek().is_some() {
            match values.next() {
                Some(value) => {
                    filled.extend(::percent_encoding::utf8_percent_encode(value, PATH_VALUE));
                }
                None => filled.push('*'),
            }
        }
    }
    format!("{filled}{rest}")
}

/// The characters a supplied PATH value is encoded away from: the delimiters that
/// would move the request out of the place its wildcard names — the path
/// separator, the query and fragment marks, and the escape itself, so an escaped
/// delimiter cannot arrive as one — plus the ones RFC 3986 does not admit in a
/// URI at all.
///
/// Encoding the escape means a value that already carries one travels encoded
/// twice (`%2f` as `%252f`). That is deliberate and not AWS's literal
/// substitution: a value is one place of the path, and a value that could carry
/// its own escapes could address a path the target does not name.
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

/// `uri` with `parameters` on its query string, appended to whatever query the
/// endpoint already carried.
///
/// The values are percent-encoded by the `percent-encoding` crate, under its
/// own query set, so a parameter carrying a space, an `&` or a non-ASCII
/// character travels as one value rather than breaking the query it is written
/// into.
///
/// Both requests this service makes on the account's behalf build their query
/// string here — an api-destination invocation and a connection's token exchange
/// ([`super::oauth`]) — so one parameter is encoded one way whichever request
/// carries it.
pub fn with_query_parameters(uri: &str, parameters: &BTreeMap<String, String>) -> String {
    /// The characters a query-string value is encoded away from: the delimiters
    /// of the query itself, plus the ones RFC 3986 does not admit in a URI at
    /// all.
    const QUERY: &::percent_encoding::AsciiSet = &::percent_encoding::CONTROLS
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

    if parameters.is_empty() {
        return uri.to_string();
    }
    let encode =
        |text: &str| ::percent_encoding::utf8_percent_encode(text, QUERY).to_string();
    let rendered: Vec<String> = parameters
        .iter()
        .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
        .collect();
    let separator = if uri.contains('?') { '&' } else { '?' };
    format!("{uri}{separator}{}", rendered.join("&"))
}

/// `body` with each of the connection's `BodyParameters` added to it.
///
/// "Additional parameters for the connection that are passed through with every
/// invocation to the HTTP endpoint" (`ConnectionHttpParameters$BodyParameters`),
/// and what EventBridge sends an api-destination invocation is a JSON document,
/// so a body parameter is a MEMBER of it. A body that is not a JSON object has
/// no members to add to and is sent exactly as the delivery built it.
fn with_body_parameters(body: &str, parameters: Option<&Vec<ConnectionBodyParameter>>) -> String {
    let Some(parameters) = parameters.filter(|list| !list.is_empty()) else {
        return body.to_string();
    };
    let Ok(::serde_json::Value::Object(mut members)) =
        ::serde_json::from_str::<::serde_json::Value>(body)
    else {
        return body.to_string();
    };
    for parameter in parameters {
        if let (Some(key), Some(value)) = (parameter.key.as_ref(), parameter.value.as_ref()) {
            members.insert(key.clone(), ::serde_json::Value::String(value.clone()));
        }
    }
    ::serde_json::Value::Object(members).to_string()
}
