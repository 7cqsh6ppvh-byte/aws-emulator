// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the refusal `RegisterConnectionType` answers a name this account has
//! ALREADY registered a custom connection type under.
//!
//! The rule under test: a create that would take a name the service already holds the
//! resource under is refused as an already-exists CONFLICT — 400 `AlreadyExistsException`,
//! the class of "a resource to be created or added already exists" — whose message names the
//! resource that collided, and the record already stored is left exactly as it was. For this
//! operation that is the fixed sentence "Connection type already exists: " followed by the
//! `ConnectionType` the request asked for, echoed exactly as sent, so a caller holding
//! several registrations can tell which name collided and SDK code matching the conflict
//! class (the create-if-absent path) fires on it instead of reading a bad request.
//!
//! The rows span what the rule generalises over — the spelling, case, length and character
//! classes of the name that collides, and how differently the second registration is
//! configured — because none of that decides the refusal: the NAME alone does. The name's
//! admitted form comes from `RegisterConnectionTypeRequest$ConnectionType` (target
//! `NameString`, length 1..255, pattern `^[\u0020-\uD7FF\uE000-\uFFFD...\t]*$`, "must be
//! prefixed with "REST-""), and the error class and its 400 from
//! `com.amazonaws.glue#AlreadyExistsException`, both read with
//! `smithy_query(query="operation",operation="RegisterConnectionType")` and
//! `smithy_query(query="shape",shape="AlreadyExistsException,NameString")` on this crate's
//! Smithy model.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator, error_code, error_message, ok};

/// The prefix the registered name must carry (`RegisterConnectionTypeRequest$ConnectionType`:
/// "must be prefixed with "REST-" to indicate it is a REST-based connector").
const PREFIX: &str = "REST-";

/// The member's documented length ceiling: `ConnectionType` targets `NameString`, length
/// 1..255.
const NAME_CEILING: usize = 255;

/// The refusal a registration under a name already registered must answer: the fixed
/// sentence, then the name the request asked for.
fn already_exists(connection_type: &str) -> String {
    format!("Connection type already exists: {connection_type}")
}

/// One row: a name that gets registered, and the authentication kinds the first and the
/// second (duplicate) registration state — deliberately different, so the only thing the
/// refusal can be decided by is the name.
struct Row {
    case: &'static str,
    name: String,
    first_auth: &'static [&'static str],
    second_auth: &'static [&'static str],
    described: bool,
}

/// The rows, differing along the axes the rule generalises over: a plain hyphenated name, the
/// shortest name the prefix admits, mixed case with punctuation, a name carrying the space
/// the member's pattern admits, a non-ASCII name inside that pattern's range, a name at the
/// member's 255-character ceiling, a name that carries the prefix twice, and a name of digits.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a plain hyphenated name, basic auth then custom",
            name: format!("{PREFIX}basic-duplicate"),
            first_auth: &["BASIC"],
            second_auth: &["CUSTOM"],
            described: true,
        },
        Row {
            case: "the shortest name the prefix admits",
            name: format!("{PREFIX}x"),
            first_auth: &["OAUTH2"],
            second_auth: &["BASIC", "CUSTOM"],
            described: false,
        },
        Row {
            case: "mixed case with punctuation",
            name: format!("{PREFIX}Mixed_Case.Type"),
            first_auth: &["CUSTOM"],
            second_auth: &["IAM"],
            described: true,
        },
        Row {
            case: "a name carrying a space the pattern admits",
            name: format!("{PREFIX}with space"),
            first_auth: &["BASIC"],
            second_auth: &["OAUTH2"],
            described: false,
        },
        Row {
            case: "a non-ASCII name inside the pattern's range",
            name: format!("{PREFIX}café-źródło"),
            first_auth: &["IAM"],
            second_auth: &["BASIC"],
            described: true,
        },
        Row {
            case: "a name at the 255-character ceiling",
            name: format!("{PREFIX}{}", "n".repeat(NAME_CEILING - PREFIX.len())),
            first_auth: &["BASIC"],
            second_auth: &["CUSTOM", "OAUTH2", "IAM"],
            described: false,
        },
        Row {
            case: "a name that carries the prefix twice",
            name: format!("{PREFIX}{PREFIX}nested"),
            first_auth: &["OAUTH2"],
            second_auth: &["BASIC"],
            described: true,
        },
        Row {
            case: "a name of digits",
            name: format!("{PREFIX}4711"),
            first_auth: &["CUSTOM"],
            second_auth: &["OAUTH2"],
            described: false,
        },
    ]
}

/// The whole registration request for `name`: the smallest one the model admits, plus the
/// authentication kinds and the description the row states.
fn registration(name: &str, authentication_types: &[&str], described: bool) -> Value {
    let mut authentication = json!({ "AuthenticationTypes": authentication_types });
    if authentication_types.contains(&"BASIC") {
        authentication["BasicAuthenticationProperties"] = json!({
            "Username": { "Name": "Username", "Required": true, "PropertyType": "USER_INPUT" },
            "Password": { "Name": "Password", "Required": true, "PropertyType": "SECRET" },
        });
    }
    if authentication_types.contains(&"OAUTH2") {
        authentication["OAuth2Properties"] = json!({
            "OAuth2GrantType": "CLIENT_CREDENTIALS",
            "ClientCredentialsProperties": {
                "TokenUrl": { "Name": "TokenUrl", "Required": true, "PropertyType": "USER_INPUT" },
                "ClientId": { "Name": "ClientId", "Required": true, "PropertyType": "USER_INPUT" },
                "ClientSecret": { "Name": "ClientSecret", "Required": true, "PropertyType": "SECRET" },
            },
        });
    }

    let mut request = json!({
        "ConnectionType": name,
        "IntegrationType": "REST",
        "ConnectionProperties": {
            "Url": {
                "Name": "ENDPOINT",
                "Required": true,
                "PropertyType": "USER_INPUT",
                "DefaultValue": "https://api.example.test",
            },
        },
        "ConnectorAuthenticationConfiguration": authentication,
        "RestConfiguration": {
            "GlobalSourceConfiguration": {
                "RequestMethod": "GET",
                "RequestPath": "/v1",
                "ResponseConfiguration": { "ResultPath": "$.records" },
            },
        },
    });
    if described {
        request["Description"] = json!(format!("the {name} data source"));
    }
    request
}

/// Read one connection type's options.
async fn describe(router: &MultiServiceRouter, connection_type: &str) -> Value {
    ok(
        router,
        "DescribeConnectionType",
        &json!({ "ConnectionType": connection_type }),
    )
    .await
}

/// Every second registration under a name this account already registered is the
/// already-exists conflict naming that name, and it changes nothing: the store holds every
/// row's registration at once, so the message is also shown to name the type the REQUEST
/// asked for rather than any other registration.
#[tokio::test]
async fn a_duplicate_registration_is_the_already_exists_conflict_naming_the_type() {
    let router = emulator();
    let rows = rows();

    // Every row registered first, so each refusal below is decided against a store that
    // holds several registrations.
    let mut registered = Vec::new();
    for row in &rows {
        let case = row.case;
        let request = registration(&row.name, row.first_auth, row.described);
        let (status, body) = call(&router, "RegisterConnectionType", &request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the first registration must be accepted, got {status} with {body}"
        );
        registered.push(describe(&router, &row.name).await);
    }

    for (row, before) in rows.iter().zip(registered.iter()) {
        let case = row.case;
        let name = &row.name;
        let expected = already_exists(name);

        // The second registration is configured differently in the members a registration
        // carries, so the name is the only thing the refusal can be decided by. A THIRD
        // attempt must earn exactly the same refusal: the conflict is a property of the
        // store, not of how often it has been asked for.
        for attempt in [2, 3] {
            let request = registration(name, row.second_auth, !row.described);
            let (status, body) = call(&router, "RegisterConnectionType", &request).await;
            assert_eq!(
                status, 400,
                "case {case:?} (attempt {attempt}): expected 400, got {status} with {body}"
            );
            assert!(
                error_code(&body).ends_with("AlreadyExistsException"),
                "case {case:?} (attempt {attempt}): expected AlreadyExistsException, got {:?}",
                error_code(&body)
            );
            assert_eq!(
                error_message(&body),
                expected,
                "case {case:?} (attempt {attempt}): expected Message {expected:?}, got {:?}",
                error_message(&body)
            );

            // The refusal names the type the request asked for and no other registration.
            for other in rows.iter().filter(|other| other.name != row.name) {
                assert!(
                    !error_message(&body).contains(&other.name),
                    "case {case:?} (attempt {attempt}): the refusal must name only the \
                     requested type, but it also names {:?}: {:?}",
                    other.name,
                    error_message(&body)
                );
            }
        }

        let after = describe(&router, name).await;
        assert_eq!(
            &after, before,
            "case {case:?}: the registered configuration must be unchanged by the refused \
             duplicates, got {after}"
        );
    }
}

/// The conflict is keyed on the name EXACTLY as registered: a name that differs from a
/// registered one by its case or by a single character is a name nothing registered, so it is
/// registered rather than refused, and a refused duplicate leaves the service able to take
/// further names.
#[tokio::test]
async fn a_name_that_only_resembles_a_registered_one_is_registered() {
    let router = emulator();

    let held = format!("{PREFIX}basic-duplicate");
    ok(
        &router,
        "RegisterConnectionType",
        &registration(&held, &["BASIC"], true),
    )
    .await;

    // Refused, so what follows is measured after a conflict.
    let (status, body) = call(
        &router,
        "RegisterConnectionType",
        &registration(&held, &["CUSTOM"], false),
    )
    .await;
    assert_eq!(
        status, 400,
        "the duplicate must be refused, got {status} with {body}"
    );

    let neighbours = [
        ("the same name in upper case", format!("{PREFIX}BASIC-DUPLICATE")),
        ("one character longer", format!("{held}1")),
        ("one character shorter", held[..held.len() - 1].to_string()),
        ("a different separator", format!("{PREFIX}basic_duplicate")),
    ];
    for (case, name) in &neighbours {
        let (status, body) = call(
            &router,
            "RegisterConnectionType",
            &registration(name, &["BASIC"], false),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?} ({name:?}): a name nothing registered must be registered, got \
             {status} with {body}"
        );
        assert_eq!(
            describe(&router, name).await["ConnectionType"].as_str(),
            Some(name.as_str()),
            "case {case:?} ({name:?}): the registration must be readable back"
        );
    }

    // And the name that did collide still holds the configuration of its FIRST registration.
    let read = describe(&router, &held).await;
    assert_eq!(
        read["Description"].as_str(),
        Some(format!("the {held} data source").as_str()),
        "the registration that was duplicated must keep its own description, got {read}"
    );
}
