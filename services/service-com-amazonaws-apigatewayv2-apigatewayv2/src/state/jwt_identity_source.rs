// SPDX-License-Identifier: CC0-1.0

//! What a JWT authorizer's `IdentitySource` may name, and the sentence one that names
//! something else is refused with.
//!
//! The member's own documentation states the rule: "For JWT, a single entry that specifies
//! where to extract the JSON Web Token (JWT) from inbound requests. Currently only
//! header-based and query parameter-based selections are supported, for example
//! $request.header.Authorization"
//! (`smithy_query(query="doc", shape="CreateAuthorizerRequest", member="IdentitySource")`).
//! So the whole list of such an authorizer is ONE selection expression, and that expression
//! names a request header or a request query-string parameter — the two forms prefixed with
//! `$`, which is the spelling an HTTP api takes ("For HTTP APIs, use selection expressions
//! prefixed with $"), and a JWT authorizer is supported only on an HTTP api.
//!
//! The list is read as the one expression it spells: "the value is a comma-separated string
//! of one or more mapping expressions" (`smithy_query(query="doc",
//! shape="IdentitySourceList")`), so a list of several entries spells one expression
//! carrying a comma, which names no single request parameter and is refused — and the
//! refusal states the expression as it was spelled, the entries joined by that separator.
//!
//! A `REQUEST` authorizer is held to none of this: its identity sources "can be headers,
//! query string parameters, stage variables, and context parameters", several of them, and
//! the list may be empty when caching is disabled — so what this module bounds is the JWT
//! authorizer alone, and both writers of an authorizer reach it through the one
//! configuration gate they share ([`super::validate_authorizer_config`]).

/// What separates the mapping expressions one identity-source value spells (see the module
/// header).
pub const IDENTITY_SOURCE_SEPARATOR: &str = ",";

/// The two selection-expression forms a JWT authorizer's identity source may take: a request
/// header and a request query-string parameter, in the `$`-prefixed spelling an HTTP api
/// takes (see the module header). The data plane reads a token from the very same two forms.
pub const JWT_IDENTITY_SOURCE_PREFIXES: &[&str] =
    &["$request.header.", "$request.querystring."];

/// Whether `source` names one request header or one request query-string parameter.
///
/// Trimmed first, because a value surrounded by whitespace names the same request parameter —
/// which is how the data plane reads an identity source too — and a form carrying no
/// parameter NAME after its prefix names no parameter at all.
fn names_a_request_parameter(source: &str) -> bool {
    let source = source.trim();
    JWT_IDENTITY_SOURCE_PREFIXES
        .iter()
        .any(|prefix| source.strip_prefix(prefix).is_some_and(|name| !name.is_empty()))
}

/// `Ok(())`, or the sentence a JWT authorizer whose `IdentitySource` names no single request
/// header or query-string parameter is refused with — the message for the operation's
/// `BadRequestException`.
///
/// A single entry of one of the two forms is the whole of what such an authorizer may be
/// configured with: anything else — several entries, an entry of another form (a stage
/// variable, a context parameter, a WebSocket api's unprefixed spelling), or no entry at all
/// — names no place a token can be extracted from, and the authorizer is refused rather than
/// stored as a configuration no request could be authorized under.
pub fn validate_jwt_identity_source(identity_source: &[String]) -> Result<(), String> {
    if let [only] = identity_source {
        if names_a_request_parameter(only) {
            return Ok(());
        }
    }
    Err(invalid_identity_source_message(identity_source))
}

/// The sentence that refusal carries: the expression the list spells, and what a JWT
/// authorizer's source has to be.
pub fn invalid_identity_source_message(identity_source: &[String]) -> String {
    format!(
        "Invalid identity source expression: {}. The source must be a request header or \
         request querystring.",
        identity_source.join(IDENTITY_SOURCE_SEPARATOR)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list from the entries given, as a request carries it.
    fn sources(entries: &[&str]) -> Vec<String> {
        entries.iter().map(|entry| (*entry).to_string()).collect()
    }

    #[test]
    fn one_request_parameter_is_admitted_and_everything_else_is_refused() {
        let cases: Vec<(&str, Vec<String>, bool)> = vec![
            (
                "one request header",
                sources(&["$request.header.Authorization"]),
                true,
            ),
            (
                "one request query-string parameter",
                sources(&["$request.querystring.token"]),
                true,
            ),
            (
                "one request header, surrounded by whitespace",
                sources(&[" $request.header.Authorization "]),
                true,
            ),
            (
                "two request parameters",
                sources(&["$request.querystring.token", "$request.header.Authorization"]),
                false,
            ),
            (
                "the same request header twice",
                sources(&["$request.header.Authorization", "$request.header.Authorization"]),
                false,
            ),
            ("a context parameter", sources(&["$context.identity.sourceIp"]), false),
            ("a stage variable", sources(&["$stagevariables.token"]), false),
            (
                "a WebSocket api's unprefixed spelling",
                sources(&["route.request.header.Auth"]),
                false,
            ),
            ("a prefix naming no parameter", sources(&["$request.header."]), false),
            ("no entry at all", Vec::new(), false),
            ("an entry with nothing in it", sources(&[""]), false),
        ];
        for (case, identity_source, admitted) in cases {
            let outcome = validate_jwt_identity_source(&identity_source);
            assert_eq!(
                outcome.is_ok(),
                admitted,
                "case {case:?}: expected admitted {admitted}, got {outcome:?}"
            );
        }
    }

    #[test]
    fn the_refusal_states_the_expression_the_list_spells() {
        let identity_source =
            sources(&["$request.querystring.token", "$request.header.Authorization"]);
        let Err(message) = validate_jwt_identity_source(&identity_source) else {
            panic!("case \"two request parameters\": expected a refusal");
        };
        assert_eq!(
            message,
            "Invalid identity source expression: \
             $request.querystring.token,$request.header.Authorization. The source must be a \
             request header or request querystring.",
            "case \"two request parameters\": expected the entries joined by the separator, got \
             {message:?}"
        );
    }
}
