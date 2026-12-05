// SPDX-License-Identifier: CC0-1.0

//! The `util.http` helpers a resolver states the HTTP RESPONSE with — AppSync's "custom
//! response headers" — and the restriction every one of them is held to.
//!
//! Two things a resolver does with them, in either language it is written in:
//!
//! * `copyHeaders(headers)` answers a COPY of the header map it was handed with the headers a
//!   resolver may not carry taken out, which is what a resolver forwarding the headers of one
//!   call onto another passes on;
//! * `addResponseHeader(name, value)` / `addResponseHeaders(map)` STATE a field the response
//!   carrying this request's result is to carry, which the plane that writes that response
//!   stamps on it (`super::super::query`).
//!
//! What is RESTRICTED is one list ([`RESTRICTED_FIELDS`], [`RESTRICTED_PREFIXES`]): the fields
//! the HTTP layer and AppSync's own front door own, which a resolver may neither set nor
//! forward. A restricted field is DROPPED wherever it is named — the copy leaves it out and
//! the response does not carry it — and what the two helpers differ in is what they SAY about
//! one: copying is the caller asking for what it may carry, so a restricted field is simply
//! left out, while STATING one is the caller naming that field and nothing else, so the field
//! being resolved reports the refusal beside its own value — classed as the denial of a stated
//! response field that it is ([`RESTRICTED_HEADER_ERROR_TYPE`]), naming the field the call
//! stated ([`restricted_header_message`]). Neither ends the resolver: the field still resolves.
//!
//! Nothing here reads or writes any state: a helper is a transformation of the value the call
//! was made with, and the field a call states travels back to the caller of the evaluation as
//! a value.

use ::serde_json::{Map as JsonMap, Value as Json};

use super::utilities::{Answer, Raised, ResponseHeader};
use super::values;

/// What one `util.http.<helper>` call came to, or `None` when `helper` names no helper of
/// this family — which the registry ([`super::utilities`]) reports as the
/// fault naming it.
pub fn call(helper: &str, args: &[Json]) -> Result<Option<Answer>, String> {
    let text = |index: usize| match args.get(index) {
        Some(Json::String(held)) => held.clone(),
        Some(Json::Null) | None => String::new(),
        Some(other) => values::rendered(other),
    };
    match helper {
        // "Copies the header fields from the map, removing the restricted headers."
        COPY_HEADERS => Ok(Some(Answer::Value(copied(
            args.first().unwrap_or(&Json::Null),
        )))),
        // "Adds a single custom header", which the response then carries.
        ADD_RESPONSE_HEADER => Ok(Some(stated_answer(::std::iter::once((
            text(0),
            args.get(1).cloned().unwrap_or(Json::Null),
        )))?)),
        // And the same call made once per member of a map.
        ADD_RESPONSE_HEADERS => {
            let Some(members) = args.first().and_then(Json::as_object) else {
                return Err(NOT_A_HEADER_MAP.to_string());
            };
            Ok(Some(stated_answer(
                members
                    .iter()
                    .map(|(name, value)| (name.clone(), value.clone())),
            )?))
        }
        _ => Ok(None),
    }
}

/// What a call stating `fields` came to: the fields the response is to carry, and one error
/// per field a resolver may not state.
fn stated_answer(
    fields: impl Iterator<Item = (String, Json)>,
) -> Result<Answer, String> {
    let mut carried = Vec::new();
    let mut refused = Vec::new();
    for (name, value) in fields {
        match stated(&name, &value)? {
            Stated::Carried(header) => carried.push(header),
            Stated::Refused(refusal) => refused.push(refusal),
        }
    }
    Ok(Answer::ResponseHeaders { carried, refused })
}

/// What stating ONE field came to.
enum Stated {
    /// A field the response carries.
    Carried(ResponseHeader),
    /// A field a resolver may not state, as the error the field being resolved reports it
    /// with.
    Refused(Raised),
}

/// The field a call asks the response to carry, or the error naming the field a resolver may
/// not state — which the response does not carry.
///
/// The VALUE is the text the language renders it as, which is what a header carries: a header
/// field is text, so a call naming a number or a boolean states that reading of it.
fn stated(name: &str, value: &Json) -> Result<Stated, String> {
    let field = name.trim();
    if field.is_empty() {
        return Err(NO_HEADER_NAME.to_string());
    }
    if restricted(field) {
        return Ok(Stated::Refused(Raised {
            message: restricted_header_message(field),
            error_type: Some(RESTRICTED_HEADER_ERROR_TYPE.to_string()),
            ..Raised::default()
        }));
    }
    let carried = match value {
        Json::String(held) => held.clone(),
        Json::Null => String::new(),
        other => values::rendered(other),
    };
    if field.len().saturating_add(carried.len()) > MAX_HEADER_BYTES {
        return Err(format!("{HEADER_TOO_LONG} {MAX_HEADER_BYTES} bytes."));
    }
    Ok(Stated::Carried(ResponseHeader {
        name: field.to_string(),
        value: carried,
    }))
}

/// `headers` with every restricted field taken out, as `copyHeaders` answers it: a map the
/// caller may carry on with. A value that is no map at all carries no header, so the copy of
/// it is the empty map.
fn copied(headers: &Json) -> Json {
    let mut kept = JsonMap::new();
    if let Some(members) = headers.as_object() {
        for (name, value) in members {
            if !restricted(name.trim()) {
                kept.insert(name.clone(), value.clone());
            }
        }
    }
    Json::Object(kept)
}

/// Whether `field` is a header a resolver may neither set nor forward: one of the fields the
/// HTTP layer itself owns ([`RESTRICTED_FIELDS`]) or one under a prefix AWS reserves
/// ([`RESTRICTED_PREFIXES`]). Read without regard to case, as a header field name is.
#[must_use]
pub fn restricted(field: &str) -> bool {
    let named = field.trim().to_ascii_lowercase();
    RESTRICTED_FIELDS.contains(&named.as_str())
        || RESTRICTED_PREFIXES
            .iter()
            .any(|prefix| named.starts_with(prefix))
}

/// The header fields a resolver may not state, by the published list of restricted response
/// headers: the fields the HTTP connection, the entity and AppSync's own front door own.
const RESTRICTED_FIELDS: &[&str] = &[
    "age",
    "allow",
    "authorization",
    "cache-control",
    "connection",
    "content-encoding",
    "content-length",
    "content-location",
    "content-md5",
    "content-range",
    "content-type",
    "date",
    "etag",
    "expect",
    "expires",
    "host",
    "keep-alive",
    "last-modified",
    "location",
    "max-forwards",
    "proxy-authenticate",
    "proxy-authorization",
    "range",
    "retry-after",
    "server",
    "set-cookie",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "user-agent",
    "via",
    "warning",
    "www-authenticate",
];

/// And the prefixes a restricted field may carry instead of a name of its own: the two AWS
/// reserves for its own fields.
const RESTRICTED_PREFIXES: &[&str] = &["x-amz-", "x-amzn-"];

/// How much one stated field may carry, name and value together: a published limit on a
/// custom response header.
const MAX_HEADER_BYTES: usize = 4 * 1024;

/// How many fields ONE evaluation may state, whichever language it is written in: a bound of
/// this emulator's own, as every other ceiling an evaluation is held to, so code stating one
/// in a loop cannot make an unbounded answer.
pub const MAX_RESPONSE_HEADERS: usize = 16;

/// The name a `copyHeaders` call is made under, and the two a response header is stated
/// under: `addResponseHeader`, which states the one field it names, and
/// `addResponseHeaders`, which states one per member of the map it is handed.
const COPY_HEADERS: &str = "copyHeaders";
/// See [`COPY_HEADERS`].
const ADD_RESPONSE_HEADER: &str = "addResponseHeader";
/// See [`COPY_HEADERS`].
const ADD_RESPONSE_HEADERS: &str = "addResponseHeaders";

/// The class AppSync reports a field a resolver may not state under — the one a client
/// branching on `errorType` reads such a denial as, which is the helper family's own and not
/// the class a calling data source states for a fault of the resolver's code.
pub const RESTRICTED_HEADER_ERROR_TYPE: &str = "ResponseHeaderError";

/// The sentence that denial states: fixed text either side of the ONE part that varies, which
/// is the name the call stated, taken as the call wrote it.
#[must_use]
pub fn restricted_header_message(name: &str) -> String {
    format!("{RESTRICTED_HEADER_OPENING}{name}{RESTRICTED_HEADER_CLOSING}")
}

/// The sentences a refusal of one of these calls states.
const RESTRICTED_HEADER_OPENING: &str = "The header name ";
/// See [`RESTRICTED_HEADER_OPENING`].
const RESTRICTED_HEADER_CLOSING: &str =
    " is restricted and cannot be included as a custom header.";
const NO_HEADER_NAME: &str = "A response header is stated under a name, and this one names \
                              nothing.";
const NOT_A_HEADER_MAP: &str = "This value is not a map of response headers.";
const HEADER_TOO_LONG: &str = "A response header carries at most";
