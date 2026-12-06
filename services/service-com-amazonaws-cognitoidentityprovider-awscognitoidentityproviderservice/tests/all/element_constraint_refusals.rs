// SPDX-License-Identifier: CC0-1.0

//! WHERE this service reports a constraint one of a COLLECTION's own elements or values
//! broke, over the wire, driven exactly as an SDK drives it (`POST /` with
//! `X-Amz-Target: AWSCognitoIdentityProviderService.<Op>`).
//!
//! The rule under test, about no operation and no member: a constraint a model declares on
//! the ELEMENT shape of a list, or on the VALUE shape of a map, is reported at the
//! COLLECTION MEMBER — the clause names that member, quotes the whole collection the request
//! carried (`[<element>, …]` for a list, `{<key>=<value>, …}` for a map) and states the
//! element or value shape's WHOLE declared set, nested inside `Member must satisfy
//! constraint: [ … ]` for a list's elements and `Map value must satisfy constraint: [ … ]`
//! for a map's values. So one offending collection is ONE validation error, however many of
//! its entries — or of one entry's constraints — were broken, and no clause names an
//! element's position.
//!
//! The rows differ along what the rule generalises over: which operation carries the
//! collection (four), whether it is a LIST or a MAP, which constraint the entry broke (a
//! length maximum, a length minimum, an expression, and a value breaking two at once), how
//! many constraints the element shape declares (two and three), how many entries the
//! collection carried, which entry was the offending one, and how many entries of one
//! collection offended. The recorded case — a callback URL one character past
//! `RedirectUrlType`'s maximum — is one row of it.
//!
//! Every set listed here is the one the model declares for the entry's shape, named with the
//! `smithy_query` call it was read from; the order a clause states a set in (the `@length`
//! maximum, its minimum, then the `@pattern`) and the rendering of the expression (the
//! modelled text without the whole-value anchors, except for a terms document's members,
//! which this endpoint quotes as written) are the ones this service's refusals are recorded
//! stating.
//!
//! The harness is the one `log_delivery_configuration.rs` builds for this service, reached
//! through the test crate root rather than copied.

use serde_json::{json, Value};
use service_common::submitted_collections::in_hashed_entry_order;
use service_common::validation::rendered_map;

use crate::log_delivery_configuration::{call, error_code, error_message, router};

/// The error every constraint refusal of this service carries.
const INVALID_PARAMETER_EXCEPTION: &str = "InvalidParameterException";

/// A `UserPoolId` inside `UserPoolIdType`'s `@length` 1..55 and its `^[\w-]+_[0-9a-zA-Z]+$`:
/// no row's request reaches a handler, so no pool has to exist.
const POOL_ID: &str = "us-east-1_collectionclauses";

/// A `ClientId` inside `ClientIdType`'s rules, for the rows whose operation names a client.
const CLIENT_ID: &str = "1h57kf5cpq17m0eml12EXAMPLE";

/// A `ClientName` inside `ClientNameType`'s rules.
const CLIENT_NAME: &str = "collection-clause-client";

/// A `Secret` inside `ClientSecretType`'s `@length` 24..64 and its `^[\w+]+$`, for the
/// machine-to-machine grant, which requires one.
const CLIENT_SECRET: &str = "s3cretvalue000000000000000";

/// The one `TermsName` and the one value of each enumerated member `CreateTerms` requires
/// (`smithy_query(query="operation",operation="CreateTerms")`:  `TermsNameType` is
/// `^(terms-of-use|privacy-policy)$`, `TermsSourceType` is `[LINK]` and
/// `TermsEnforcementType` is `[NONE]`).
const TERMS_NAME: &str = "terms-of-use";
const TERMS_SOURCE: &str = "LINK";
const TERMS_ENFORCEMENT: &str = "NONE";

/// A `LinksType` KEY inside `LanguageIdType`'s expression, and a second one, so a row can
/// carry two entries (`smithy_query(query="shape",shape="LinksType")`).
const DEFAULT_LANGUAGE: &str = "cognito:default";
const ENGLISH_LANGUAGE: &str = "cognito:english";

/// The envelope the framework states one broken constraint in.
fn one_validation_error(clause: &str) -> String {
    format!("1 validation error detected: {clause}")
}

/// The envelope it states several in, over the clauses in the order this endpoint states
/// them.
fn validation_errors(clauses: &[String]) -> String {
    format!(
        "{} validation errors detected: {}",
        clauses.len(),
        clauses.join("; ")
    )
}

/// The clause a refusal states at `member` for the collection `quoted` it held.
fn clause(quoted: &str, member: &str, requirement: &str) -> String {
    format!("Value '{quoted}' at '{member}' failed to satisfy constraint: {requirement}")
}

/// A list as a clause quotes it: the elements in position order, comma separated, in
/// brackets.
fn rendered_list(elements: &[&str]) -> String {
    format!("[{}]", elements.join(", "))
}

/// The requirement nested at a LIST member for a constraint its ELEMENTS broke.
fn element_set(requirements: &[String]) -> String {
    format!(
        "Member must satisfy constraint: [{}]",
        requirements.join(", ")
    )
}

/// The requirement nested at a MAP member for a constraint its VALUES broke.
fn map_value_set(requirements: &[String]) -> String {
    format!(
        "Map value must satisfy constraint: [{}]",
        requirements.join(", ")
    )
}

/// The requirement half of a length MAXIMUM, of a length MINIMUM and of a `@pattern`.
fn at_most(bound: usize) -> String {
    format!("Member must have length less than or equal to {bound}")
}
fn at_least(bound: usize) -> String {
    format!("Member must have length greater than or equal to {bound}")
}
fn must_match(expression: &str) -> String {
    format!("Member must satisfy regular expression pattern: {expression}")
}

/// The set `RedirectUrlType` declares, as a clause nests it at the list member carrying it:
/// `@length` 1..1024 and `@pattern ^[\p{L}\p{M}\p{S}\p{N}\p{P}]+$`
/// (`smithy_query(query="shape",shape="RedirectUrlType")`), the expression quoted as this
/// endpoint quotes one.
fn redirect_url_set() -> String {
    element_set(&[
        at_most(1024),
        at_least(1),
        must_match(r"[\p{L}\p{M}\p{S}\p{N}\p{P}]+"),
    ])
}

/// The set `ScopeType` declares: `@length` 1..256 and
/// `@pattern ^[\x21\x23-\x5B\x5D-\x7E]+$`
/// (`smithy_query(query="shape",shape="ScopeType")`).
fn scope_set() -> String {
    element_set(&[
        at_most(256),
        at_least(1),
        must_match(r"[\x21\x23-\x5B\x5D-\x7E]+"),
    ])
}

/// The set `ProviderNameType` declares: `@length` 1..32 and
/// `@pattern ^[\p{L}\p{M}\p{S}\p{N}\p{P}\p{Z}]+$`
/// (`smithy_query(query="shape",shape="ProviderNameType")`).
fn provider_name_set() -> String {
    element_set(&[
        at_most(32),
        at_least(1),
        must_match(r"[\p{L}\p{M}\p{S}\p{N}\p{P}\p{Z}]+"),
    ])
}

/// The set `ClientPermissionType` declares, which is a `@length` 1..2048 and no expression
/// at all (`smithy_query(query="shape",shape="ClientPermissionType")`) — the two-sentence
/// set beside the three-sentence ones above.
fn client_permission_set() -> String {
    element_set(&[at_most(2048), at_least(1)])
}

/// The set `LinkUrlType`, the VALUE shape of `LinksType`, declares: `@length` 1..1024 and
/// `@pattern ^[\p{L}\p{M}\p{S}\p{N}\p{P}]+$`
/// (`smithy_query(query="shape",shape="LinksType")`). A terms document's members quote the
/// expression as the model writes it, anchors included.
fn link_url_set() -> String {
    map_value_set(&[
        at_most(1024),
        at_least(1),
        must_match(r"^[\p{L}\p{M}\p{S}\p{N}\p{P}]+$"),
    ])
}

/// A URL of `length` characters, inside `RedirectUrlType`'s expression.
fn url_of(length: usize) -> String {
    let prefix = "https://example.com/";
    format!("{prefix}{}", "c".repeat(length - prefix.len()))
}

/// A `CreateUserPoolClient` request carrying `member` set to `value`.
fn create_client(member: &str, value: Value) -> Value {
    let mut body = json!({ "UserPoolId": POOL_ID, "ClientName": CLIENT_NAME });
    if let Some(target) = body.as_object_mut() {
        target.insert(member.to_string(), value);
    }
    body
}

/// A `CreateTerms` request whose `Links` map carries `entries`.
fn create_terms(entries: &[(&str, &str)]) -> Value {
    let mut links = json!({});
    if let Some(target) = links.as_object_mut() {
        for (key, value) in entries {
            target.insert((*key).to_string(), json!(value));
        }
    }
    json!({
        "UserPoolId": POOL_ID,
        "ClientId": CLIENT_ID,
        "TermsName": TERMS_NAME,
        "TermsSource": TERMS_SOURCE,
        "Enforcement": TERMS_ENFORCEMENT,
        "Links": links,
    })
}

/// A `GetClientToken` request asking for `scopes`.
fn get_client_token(scopes: Value) -> Value {
    json!({
        "ClientId": CLIENT_ID,
        "Secret": CLIENT_SECRET,
        "Scopes": scopes,
    })
}

/// The map `entries` as a clause quotes it: the entries in the order the table holding them
/// is walked, each `<key>=<value>`, in braces — both read from the shared derivations rather
/// than transcribed here.
fn rendered_entries(entries: &[(&str, &str)]) -> String {
    let owned: Vec<(String, String)> = entries
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect();
    let ordered = in_hashed_entry_order(&owned).expect("the entries have a stated order");
    rendered_map(&ordered)
}

/// One row: the request an entry's own constraint refuses, and the clause the refusal states
/// at the collection that entry belongs to.
struct Row {
    case: &'static str,
    operation: &'static str,
    body: Value,
    member: &'static str,
    quoted: String,
    requirement: String,
}

/// The rows, built here because each carries an owned JSON body.
fn rows() -> Vec<Row> {
    // The recorded case: a callback URL one character past `RedirectUrlType`'s maximum.
    let past_the_maximum = url_of(1025);
    let outside_the_expression = "https://example.com/a b";
    let past_the_scope_maximum = format!("resource/{}", "b".repeat(256));
    let past_the_provider_maximum = "p".repeat(33);
    let past_the_permission_maximum = "a".repeat(2049);
    let past_the_link_maximum = url_of(1025);
    vec![
        Row {
            case: "a callback URL one character past the element maximum",
            operation: "CreateUserPoolClient",
            body: create_client("CallbackURLs", json!([&past_the_maximum])),
            member: "callbackURLs",
            quoted: rendered_list(&[&past_the_maximum]),
            requirement: redirect_url_set(),
        },
        Row {
            case: "the same list, with the offending URL at the SECOND position",
            operation: "CreateUserPoolClient",
            body: create_client(
                "CallbackURLs",
                json!(["https://example.com/ok", &past_the_maximum]),
            ),
            member: "callbackURLs",
            quoted: rendered_list(&["https://example.com/ok", &past_the_maximum]),
            requirement: redirect_url_set(),
        },
        Row {
            case: "a callback URL submitted EMPTY, which breaks two of the element's rules",
            operation: "CreateUserPoolClient",
            body: create_client("CallbackURLs", json!([""])),
            member: "callbackURLs",
            quoted: rendered_list(&[""]),
            requirement: redirect_url_set(),
        },
        Row {
            case: "TWO offending URLs in one list, which is still one validation error",
            operation: "CreateUserPoolClient",
            body: create_client("CallbackURLs", json!(["", &past_the_maximum])),
            member: "callbackURLs",
            quoted: rendered_list(&["", &past_the_maximum]),
            requirement: redirect_url_set(),
        },
        Row {
            case: "a logout URL outside the element shape's expression",
            operation: "CreateUserPoolClient",
            body: create_client("LogoutURLs", json!([outside_the_expression])),
            member: "logoutURLs",
            quoted: rendered_list(&[outside_the_expression]),
            requirement: redirect_url_set(),
        },
        Row {
            case: "a callback URL list on the UPDATE of a client, the same element shape",
            operation: "UpdateUserPoolClient",
            body: json!({
                "UserPoolId": POOL_ID,
                "ClientId": CLIENT_ID,
                "CallbackURLs": [&past_the_maximum],
            }),
            member: "callbackURLs",
            quoted: rendered_list(&[&past_the_maximum]),
            requirement: redirect_url_set(),
        },
        Row {
            case: "an identity provider name past the element maximum",
            operation: "CreateUserPoolClient",
            body: create_client(
                "SupportedIdentityProviders",
                json!([&past_the_provider_maximum]),
            ),
            member: "supportedIdentityProviders",
            quoted: rendered_list(&[&past_the_provider_maximum]),
            requirement: provider_name_set(),
        },
        Row {
            case: "a read attribute past the element maximum, whose shape declares two rules",
            operation: "CreateUserPoolClient",
            body: create_client("ReadAttributes", json!([&past_the_permission_maximum])),
            member: "readAttributes",
            quoted: rendered_list(&[&past_the_permission_maximum]),
            requirement: client_permission_set(),
        },
        Row {
            case: "a scope past the element maximum, on the machine-to-machine grant",
            operation: "GetClientToken",
            body: get_client_token(json!([&past_the_scope_maximum])),
            member: "scopes",
            quoted: rendered_list(&[&past_the_scope_maximum]),
            requirement: scope_set(),
        },
        Row {
            case: "a scope submitted EMPTY, under the element minimum",
            operation: "GetClientToken",
            body: get_client_token(json!(["openid", ""])),
            member: "scopes",
            quoted: rendered_list(&["openid", ""]),
            requirement: scope_set(),
        },
        Row {
            case: "a terms link VALUE past the map value's maximum",
            operation: "CreateTerms",
            body: create_terms(&[(DEFAULT_LANGUAGE, &past_the_link_maximum)]),
            member: "links",
            quoted: rendered_entries(&[(DEFAULT_LANGUAGE, &past_the_link_maximum)]),
            requirement: link_url_set(),
        },
        Row {
            case: "a terms link VALUE submitted empty, under the map value's minimum",
            operation: "CreateTerms",
            body: create_terms(&[(DEFAULT_LANGUAGE, "")]),
            member: "links",
            quoted: rendered_entries(&[(DEFAULT_LANGUAGE, "")]),
            requirement: link_url_set(),
        },
        Row {
            case: "TWO offending entries of one terms-link map, still one validation error",
            operation: "CreateTerms",
            body: create_terms(&[
                (DEFAULT_LANGUAGE, ""),
                (ENGLISH_LANGUAGE, &past_the_link_maximum),
            ]),
            member: "links",
            quoted: rendered_entries(&[
                (DEFAULT_LANGUAGE, ""),
                (ENGLISH_LANGUAGE, &past_the_link_maximum),
            ]),
            requirement: link_url_set(),
        },
        Row {
            case: "one offending entry beside an acceptable one, which quotes the whole map",
            operation: "CreateTerms",
            body: create_terms(&[
                (DEFAULT_LANGUAGE, "https://example.com/terms"),
                (ENGLISH_LANGUAGE, ""),
            ]),
            member: "links",
            quoted: rendered_entries(&[
                (DEFAULT_LANGUAGE, "https://example.com/terms"),
                (ENGLISH_LANGUAGE, ""),
            ]),
            requirement: link_url_set(),
        },
    ]
}

#[tokio::test]
async fn a_collections_entry_is_refused_at_the_collection_with_its_whole_set() {
    let router = router();

    for row in rows() {
        let case = row.case;
        let (status, payload) = call(&router, row.operation, &row.body).await;
        assert_eq!(
            (status, error_code(&payload)),
            (400, INVALID_PARAMETER_EXCEPTION),
            "case {case:?}: an entry outside its shape's rules is refused, got {status} \
             with {payload}"
        );
        let message = error_message(&payload);
        let expected = one_validation_error(&clause(&row.quoted, row.member, &row.requirement));
        assert_eq!(
            message, expected,
            "case {case:?}: expected {expected:?}, got {message:?}"
        );
        // The clause names the COLLECTION: no position inside it, and no step into it.
        assert!(
            !message.contains(".member'") && !message.contains(&format!("{}.", row.member)),
            "case {case:?}: no clause may name an entry's own position, got {message:?}"
        );
    }
}

#[tokio::test]
async fn two_offending_collections_of_one_request_are_two_validation_errors() {
    let router = router();

    // Each collection is one validation error, and the clauses are stated in the order the
    // walk finds the members: `CallbackURLs` before `LogoutURLs`
    // (`smithy_query(query="operation",operation="CreateUserPoolClient")` lists them in
    // that order).
    let past_the_maximum = url_of(1025);
    let body = json!({
        "UserPoolId": POOL_ID,
        "ClientName": CLIENT_NAME,
        "CallbackURLs": [&past_the_maximum],
        "LogoutURLs": [""],
    });
    let (status, payload) = call(&router, "CreateUserPoolClient", &body).await;
    assert_eq!(
        (status, error_code(&payload)),
        (400, INVALID_PARAMETER_EXCEPTION),
        "two offending collections are refused, got {status} with {payload}"
    );
    let expected = validation_errors(&[
        clause(
            &rendered_list(&[&past_the_maximum]),
            "callbackURLs",
            &redirect_url_set(),
        ),
        clause(&rendered_list(&[""]), "logoutURLs", &redirect_url_set()),
    ]);
    let message = error_message(&payload);
    assert_eq!(
        message, expected,
        "expected one clause per offending collection: {expected:?}, got {message:?}"
    );
}

#[tokio::test]
async fn a_collection_every_entry_of_which_satisfies_its_shape_is_not_refused_for_it() {
    let router = router();

    // The boundary of the rule: entries inside every constraint their shape declares earn
    // no clause at all, so the request is answered by what it addresses — a pool this suite
    // never created — rather than by a refusal naming the collection.
    let rows: [(&str, Value); 3] = [
        (
            "a callback URL of exactly the element maximum",
            create_client("CallbackURLs", json!([url_of(1024)])),
        ),
        (
            "a one-character callback URL, exactly the element minimum",
            create_client("CallbackURLs", json!(["c"])),
        ),
        (
            "an empty collection, which has no entry to refuse",
            create_client("CallbackURLs", json!([])),
        ),
    ];
    for (case, body) in rows {
        let (status, payload) = call(&router, "CreateUserPoolClient", &body).await;
        let message = error_message(&payload);
        assert!(
            !message.contains("callbackURLs"),
            "case {case:?}: no clause may name the collection, got {status} with {payload}"
        );
    }
}
