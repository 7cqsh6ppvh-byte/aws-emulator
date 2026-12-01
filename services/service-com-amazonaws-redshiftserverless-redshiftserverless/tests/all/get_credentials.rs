// SPDX-License-Identifier: CC0-1.0

//! `GetCredentials`: the temporary database credentials this service issues, and WHICH
//! refusal it answers a request it will not issue them for with.
//!
//! Every case drives the real request path — `MultiServiceRouter::dispatch` with `POST /`,
//! `X-Amz-Target: RedshiftServerless.<Operation>` and an awsJson1_1 body — so the
//! modelled-constraint walk, the protocol codec and the handler all take part, exactly as
//! they do for an SDK client.
//!
//! Four rules are under test, each over a TABLE of inputs rather than one request:
//!
//! 1. The `workgroupName` a request names is RESOLVED against this service's state, and a
//!    name no workgroup of this account has is reported as that workgroup missing — the
//!    modelled `ResourceNotFoundException`, worded from the name asked for. That holds for
//!    a name no workgroup COULD have as well: a value outside the length or character set
//!    `CreateWorkgroup` accepts names no workgroup either, which the rows assert by
//!    watching that create refuse it.
//! 2. The modelled constraints of `customDomainName` are applied by the operation, each
//!    worded as AWS words that class: a length the API will not take names the member, the
//!    LENGTH of the submitted value and the two bounds the model declares for it, and a
//!    value the modelled expression does not admit names the member and that expression —
//!    neither echoes the value. Both the bounds and the expression are read out of the model
//!    snapshot here rather than written down, and the rows span each bound and one past it.
//! 3. A request this service WILL issue credentials for is answered with the database user
//!    the calling identity maps to and a freshly minted password that expires at the
//!    instant the response reports, over the documented lifetime window.
//! 4. A request that names no workgroup at all is answered as the workgroup it did not name
//!    being missing, and one scoped to a custom domain name no workgroup is linked to as
//!    that workgroup being missing too.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::namespace_workgroup_lifecycle::{
    call, create_namespace, create_workgroup, emulator, error_code,
};

/// The published model snapshot this crate is generated from, embedded at compile time so
/// the bounds a refusal reports are checked against the MODEL rather than against a copy of
/// it.
const SNAPSHOT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/smithy-model/com-amazonaws-redshiftserverless-redshiftserverless.json"
));

/// The shape `GetCredentialsRequest$customDomainName` targets, whose `@length` the refusal
/// in rule 2 reports.
const CUSTOM_DOMAIN_NAME_SHAPE: &str = "com.amazonaws.redshiftserverless#CustomDomainName";

/// The shape `GetCredentialsRequest$workgroupName` targets, whose `@length` bounds the names
/// a workgroup can be created under.
const WORKGROUP_NAME_SHAPE: &str = "com.amazonaws.redshiftserverless#WorkgroupName";

/// The `message` of an error envelope.
fn error_message(body: &Value) -> String {
    body.get("message")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// The inclusive `@length` bounds the snapshot declares for `shape_id`.
fn model_length(shape_id: &str) -> (usize, usize) {
    let parsed: Value = serde_json::from_str(SNAPSHOT).expect("the model snapshot is JSON");
    let length = &parsed["shapes"][shape_id]["traits"]["smithy.api#length"];
    let bound = |name: &str| {
        usize::try_from(
            length[name]
                .as_u64()
                .unwrap_or_else(|| panic!("the snapshot declares a {name} length for {shape_id}")),
        )
        .expect("a declared length bound fits")
    };
    (bound("min"), bound("max"))
}

/// The `@pattern` expression the snapshot declares for `shape_id`, as the model spells it.
fn model_pattern(shape_id: &str) -> String {
    let parsed: Value = serde_json::from_str(SNAPSHOT).expect("the model snapshot is JSON");
    parsed["shapes"][shape_id]["traits"]["smithy.api#pattern"]
        .as_str()
        .unwrap_or_else(|| panic!("the snapshot declares a pattern for {shape_id}"))
        .to_string()
}

/// The whole message AWS refuses a parameter whose value its expression does not admit
/// with: the member, and the expression read out of the model.
fn pattern_refusal() -> String {
    format!(
        "Parameter customDomainName failed to satisfy constraint: Member must satisfy regular \
         expression pattern: {}",
        model_pattern(CUSTOM_DOMAIN_NAME_SHAPE)
    )
}

/// The whole message AWS refuses a parameter whose length it will not take with, for a
/// `customDomainName` of `length` characters: the bounds come from the model, and only the
/// length is the request's.
fn length_refusal(length: usize) -> String {
    let (min, max) = model_length(CUSTOM_DOMAIN_NAME_SHAPE);
    format!(
        "Invalid length for parameter customDomainName, value: {length}, valid min length: \
         {min}, valid max length: {max}"
    )
}

/// How this service states that a workgroup name resolves to nothing.
fn workgroup_not_found(name: &str) -> String {
    format!("Serverless workgroup {name} not found.")
}

/// How AWS states that the custom domain name a request scoped its credentials to belongs to
/// no workgroup: entirely fixed text, naming no part of the request.
const CUSTOM_DOMAIN_NOT_LINKED: &str = "Custom domain name is not linked to a workgroup.";

/// A `GetCredentials` call with `body`.
async fn get_credentials(router: &MultiServiceRouter, body: Value) -> (u16, Value) {
    call(router, "GetCredentials", body).await
}

/// One name no workgroup of the account holds: why it is interesting, the name, and whether
/// a workgroup could ever carry it.
struct MissingName {
    case: &'static str,
    name: String,
    /// `false` for a name outside the modelled length or character set, which
    /// `CreateWorkgroup` refuses — so no workgroup can ever carry it and the lookup can only
    /// ever resolve to nothing. The rows assert that refusal rather than asserting the
    /// claim.
    could_exist: bool,
}

/// The names rule 1 is driven over: shorter than the modelled minimum (the recorded `rs`
/// among them), longer than the modelled maximum, outside the character set, and well-formed
/// names nothing was created under — including both published length bounds.
fn missing_names() -> Vec<MissingName> {
    let (min, max) = model_length(WORKGROUP_NAME_SHAPE);
    vec![
        MissingName {
            case: "shorter than the modelled minimum",
            name: "rs".to_string(),
            could_exist: false,
        },
        MissingName {
            case: "a single character",
            name: "a".to_string(),
            could_exist: false,
        },
        MissingName {
            case: "one character past the modelled maximum",
            name: "w".repeat(max + 1),
            could_exist: false,
        },
        MissingName {
            case: "upper case, outside the modelled character set",
            name: "UPPER-WG".to_string(),
            could_exist: false,
        },
        MissingName {
            case: "an underscore, outside the modelled character set",
            name: "under_score".to_string(),
            could_exist: false,
        },
        MissingName {
            case: "at the modelled minimum, never created",
            name: "w".repeat(min),
            could_exist: true,
        },
        MissingName {
            case: "at the modelled maximum, never created",
            name: "w".repeat(max),
            could_exist: true,
        },
        MissingName {
            case: "well formed with digits and hyphens, never created",
            name: "never-created-wg-2026".to_string(),
            could_exist: true,
        },
    ]
}

// ---------------------------------------------------------------------------
// Rule 1: the workgroup name is resolved, never refused as a constraint.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_workgroup_name_that_resolves_to_nothing_is_reported_as_that_workgroup_missing() {
    let router = emulator();
    // One workgroup DOES exist, so what the rows below meet is a lookup that found nothing
    // rather than an empty store.
    create_namespace(&router, "credentials-ns").await;
    create_workgroup(&router, "credentials-wg", "credentials-ns").await;

    for row in missing_names() {
        let case = row.case;
        let (status, body) = get_credentials(&router, json!({ "workgroupName": row.name })).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ResourceNotFoundException"),
            "case {case:?} on {:?}: got {status} with {body}",
            row.name
        );
        assert_eq!(
            error_message(&body),
            workgroup_not_found(&row.name),
            "case {case:?} on {:?}: got {body}",
            row.name
        );
        assert_eq!(
            body["resourceName"].as_str(),
            Some(row.name.as_str()),
            "case {case:?} on {:?}: the refusal names the resource looked for, got {body}",
            row.name
        );

        if !row.could_exist {
            // The claim the row stands on: no workgroup can carry this name, so the lookup
            // can only ever resolve to nothing.
            let (status, refused) = call(
                &router,
                "CreateWorkgroup",
                json!({ "workgroupName": row.name, "namespaceName": "credentials-ns" }),
            )
            .await;
            assert_eq!(
                (status, error_code(&refused).as_str()),
                (400, "ValidationException"),
                "case {case:?} on {:?}: no workgroup may be created under this name, got \
                 {status} with {refused}",
                row.name
            );
        }
    }
}

// ---------------------------------------------------------------------------
// Rule 2: a length this API will not take names the length and the bounds.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_custom_domain_name_outside_the_modelled_length_names_the_length_and_the_bounds() {
    let (min, max) = model_length(CUSTOM_DOMAIN_NAME_SHAPE);
    // One past each published bound, a far longer value, and a value whose characters are
    // multi-byte — the length is counted in characters, as the constraint counts them.
    let rows: Vec<(&str, String)> = vec![
        ("shorter than the minimum: the empty value", String::new()),
        (
            "one character past the maximum",
            format!("{}.example.com", "a".repeat(max + 1 - ".example.com".len())),
        ),
        ("far past the maximum", "x".repeat(1024)),
        (
            "past the maximum in characters, further in bytes",
            "é".repeat(max + 1),
        ),
    ];

    let router = emulator();
    for (case, value) in rows {
        let (status, body) = get_credentials(&router, json!({ "customDomainName": value })).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: got {status} with {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message,
            length_refusal(value.chars().count()),
            "case {case:?}: got {message:?}"
        );
        assert!(
            value.is_empty() || !message.contains(&value),
            "case {case:?}: the refusal must report the length, not the value, got {message:?}"
        );
    }

    // A value of accepted length AND accepted syntax gets past the input rules and is
    // answered for the custom domain name it names, which no workgroup is linked to. The
    // rows reach the published length maximum, which is what makes it the maximum.
    let longest = format!(
        "{}.{}.{}.{}",
        "a".repeat(63),
        "b".repeat(63),
        "c".repeat(63),
        "d".repeat(max - 63 * 3 - 3)
    );
    for (case, value) in [
        ("the shortest the expression admits", "a.bc".to_string()),
        ("an ordinary domain name", "analytics.example.com".to_string()),
        ("at the length maximum", longest),
    ] {
        assert!(
            value.chars().count() >= min && value.chars().count() <= max,
            "case {case:?}: the row must be a length the API takes, got {}",
            value.chars().count()
        );
        let (status, body) = get_credentials(&router, json!({ "customDomainName": value })).await;
        let message = error_message(&body);
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ResourceNotFoundException"),
            "case {case:?}: got {status} with {body}"
        );
        assert_eq!(
            message, CUSTOM_DOMAIN_NOT_LINKED,
            "case {case:?}: a value the API takes must not be refused as a constraint, got \
             {message:?}"
        );
    }
}

#[tokio::test]
async fn a_database_name_outside_the_documented_length_names_the_length_and_the_bounds() {
    // The SAME refusal, over another member whose length this API bounds: `dbName` is
    // documented "Must be 1 to 64 alphanumeric characters or hyphens"
    // (`smithy_query(query="doc", shape="GetCredentialsRequest", member="dbName")`), which
    // the model carries no `@length` for — so the bounds are the documented ones and the
    // wording is the one every parameter length is refused with.
    let (min, max) = (1usize, 64usize);
    let router = emulator();
    create_namespace(&router, "dbname-ns").await;
    create_workgroup(&router, "dbname-wg", "dbname-ns").await;

    for (case, value) in [
        ("the empty value", String::new()),
        ("one character past the maximum", "d".repeat(max + 1)),
        ("far past the maximum", "e".repeat(600)),
    ] {
        let (status, body) = get_credentials(
            &router,
            json!({ "workgroupName": "dbname-wg", "dbName": value }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: got {status} with {body}"
        );
        assert_eq!(
            error_message(&body),
            format!(
                "Invalid length for parameter dbName, value: {}, valid min length: {min}, \
                 valid max length: {max}",
                value.chars().count()
            ),
            "case {case:?}: got {body}"
        );
    }

    // Both documented bounds are themselves accepted lengths, so a name at either end is
    // issued credentials rather than refused.
    for (case, value) in [
        ("at the minimum", "d".to_string()),
        ("at the maximum", "f".repeat(max)),
        ("an ordinary database name", "analytics".to_string()),
    ] {
        assert!(
            (min..=max).contains(&value.chars().count()),
            "case {case:?}: the row must be a length the API takes"
        );
        let (status, body) = get_credentials(
            &router,
            json!({ "workgroupName": "dbname-wg", "dbName": value }),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: a length the API takes must be served, got {status} with {body}"
        );
    }
}

#[tokio::test]
async fn a_custom_domain_name_the_modelled_expression_rejects_names_the_expression() {
    // Values of accepted LENGTH that the modelled expression does not admit, differing along
    // what it constrains: the dotted form, the character set, a label's bounds and where a
    // hyphen may sit. Every row is checked against the expression the model declares, which
    // uses look-around and is therefore not applied by the request boundary at all.
    let rows = [
        ("no dot at all", "nodot".to_string()),
        ("a space", "not a domain.com".to_string()),
        ("an underscore", "under_score.example.com".to_string()),
        ("a leading hyphen on a label", "-leading.example.com".to_string()),
        ("a trailing hyphen on a label", "trailing-.example.com".to_string()),
        ("an empty label", "a..b".to_string()),
        ("a trailing dot", "example.com.".to_string()),
        ("a single-character final label", "x.y".to_string()),
        (
            "a label one character past 63",
            format!("{}.com", "a".repeat(64)),
        ),
    ];

    let (min, max) = model_length(CUSTOM_DOMAIN_NAME_SHAPE);
    let router = emulator();
    for (case, value) in rows {
        let length = value.chars().count();
        assert!(
            (min..=max).contains(&length),
            "case {case:?}: the row must be a length the API takes, got {length}"
        );
        let (status, body) = get_credentials(&router, json!({ "customDomainName": value })).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: got {status} with {body}"
        );
        let message = error_message(&body);
        assert_eq!(
            message,
            pattern_refusal(),
            "case {case:?}: got {message:?}"
        );
        assert!(
            !message.contains(&value),
            "case {case:?}: the refusal must name the expression, not the value, got {message:?}"
        );
    }
}

#[tokio::test]
async fn the_length_of_a_custom_domain_name_is_judged_before_any_workgroup_is_looked_up() {
    // A request wrong in BOTH ways: the parameter the API will not take is what it is
    // refused for, whatever the other member names.
    let (_, max) = model_length(CUSTOM_DOMAIN_NAME_SHAPE);
    let router = emulator();
    let too_long = "z".repeat(max + 1);
    for (case, workgroup_name) in [
        ("a workgroup name nothing was created under", "never-created"),
        ("a workgroup name no workgroup could have", "rs"),
    ] {
        let (status, body) = get_credentials(
            &router,
            json!({ "customDomainName": too_long, "workgroupName": workgroup_name }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: got {status} with {body}"
        );
        assert_eq!(
            error_message(&body),
            length_refusal(too_long.chars().count()),
            "case {case:?}: got {body}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 3: what a request this service issues credentials for is answered with.
// ---------------------------------------------------------------------------

/// The lifetime window `GetCredentials` documents: "By default, the temporary credentials
/// expire in 900 seconds. You can optionally specify a duration between 900 seconds (15
/// minutes) and 3600 seconds (60 minutes)."
const DURATION_DEFAULT: i64 = 900;
const DURATION_MIN: i64 = 900;
const DURATION_MAX: i64 = 3600;

/// How far the reported expiry may sit from this machine's own reading of
/// `now + <lifetime>`: generous, because what is under test is the lifetime the response
/// promises and not how fast the host runs.
const EXPIRY_SKEW_SECONDS: i64 = 300;

/// Seconds since the epoch, now.
fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("the clock is after the epoch")
        .as_secs() as i64
}

#[tokio::test]
async fn credentials_are_issued_for_a_workgroup_this_account_holds() {
    let router = emulator();
    create_namespace(&router, "issue-ns").await;
    let created = create_workgroup(&router, "issue-wg", "issue-ns").await;

    // (case, the request beyond the workgroup name, the lifetime it must get)
    let rows: Vec<(&str, Value, i64)> = vec![
        ("no lifetime named", json!({}), DURATION_DEFAULT),
        (
            "the shortest documented lifetime",
            json!({ "durationSeconds": DURATION_MIN }),
            DURATION_MIN,
        ),
        (
            "a lifetime inside the window",
            json!({ "durationSeconds": 1800 }),
            1800,
        ),
        (
            "the longest documented lifetime",
            json!({ "durationSeconds": DURATION_MAX }),
            DURATION_MAX,
        ),
        (
            "a database named",
            json!({ "dbName": "dev" }),
            DURATION_DEFAULT,
        ),
        (
            "a database and a lifetime named",
            json!({ "dbName": "analytics", "durationSeconds": 2700 }),
            2700,
        ),
    ];

    let mut passwords: Vec<String> = Vec::new();
    for (case, extra, lifetime) in rows {
        let mut request = json!({ "workgroupName": "issue-wg" });
        if let (Some(object), Some(extra)) = (request.as_object_mut(), extra.as_object()) {
            for (member, value) in extra {
                object.insert(member.clone(), value.clone());
            }
        }
        let issued_at = now_secs();
        let (status, body) = get_credentials(&router, request).await;
        assert_eq!(status, 200, "case {case:?}: got {status} with {body}");

        let db_user = body["dbUser"].as_str().unwrap_or_default().to_string();
        assert!(
            db_user.starts_with("IAM:") || db_user.starts_with("IAMR:"),
            "case {case:?}: the database user must name the calling identity's kind, got \
             {db_user:?}"
        );
        let db_password = body["dbPassword"].as_str().unwrap_or_default().to_string();
        assert!(
            db_password.len() >= 16,
            "case {case:?}: expected a minted password, got {db_password:?}"
        );
        assert!(
            !db_password.contains("issue-wg") && !db_password.contains(&db_user),
            "case {case:?}: the password must not be derived from the request, got \
             {db_password:?}"
        );
        assert!(
            passwords.iter().all(|held| *held != db_password),
            "case {case:?}: every call must mint its own password, got one already issued"
        );
        passwords.push(db_password);

        // An `awsJson1_1` timestamp with no `@timestampFormat` of its own goes onto the wire
        // as epoch SECONDS, which the protocol writes with its fractional part.
        let expiration = body["expiration"]
            .as_f64()
            .unwrap_or_else(|| panic!("case {case:?}: an expiry instant, got {body}"));
        let promised = (issued_at + lifetime) as f64;
        assert!(
            (expiration - promised).abs() <= EXPIRY_SKEW_SECONDS as f64,
            "case {case:?}: expected the password to expire around {promised}, got {expiration}"
        );
    }

    // Issuing credentials changes nothing a later caller reads about the workgroup itself.
    let (status, read) = call(&router, "GetWorkgroup", json!({ "workgroupName": "issue-wg" })).await;
    assert_eq!(status, 200, "GetWorkgroup expected 200, got {status} {read}");
    for member in ["workgroupId", "workgroupArn", "namespaceName", "endpoint"] {
        assert_eq!(
            read["workgroup"][member], created[member],
            "the issued credentials must not change {member}, got {read}"
        );
    }
}

#[tokio::test]
async fn a_lifetime_outside_the_documented_window_is_refused_naming_the_window() {
    let router = emulator();
    create_namespace(&router, "window-ns").await;
    create_workgroup(&router, "window-wg", "window-ns").await;

    for (case, seconds) in [
        ("one second under the minimum", DURATION_MIN - 1),
        ("one second over the maximum", DURATION_MAX + 1),
        ("none at all", 0),
        ("negative", -1),
        ("a whole day", 86_400),
    ] {
        let (status, body) = get_credentials(
            &router,
            json!({ "workgroupName": "window-wg", "durationSeconds": seconds }),
        )
        .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: got {status} with {body}"
        );
        assert_eq!(
            error_message(&body),
            format!("Token duration must be between {DURATION_MIN} and {DURATION_MAX} seconds"),
            "case {case:?}: got {body}"
        );
    }
}

// ---------------------------------------------------------------------------
// Rule 4: a request that names no workgroup to issue credentials for.
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_custom_domain_name_no_workgroup_is_linked_to_is_reported_as_that_workgroup_missing() {
    let router = emulator();
    // A workgroup exists, and it is linked to no custom domain name — nothing in this API
    // links one yet — so every name below resolves to no workgroup at all.
    create_namespace(&router, "domain-ns").await;
    create_workgroup(&router, "domain-wg", "domain-ns").await;

    for (case, request) in [
        (
            "a domain name alone",
            json!({ "customDomainName": "warehouse.example.com" }),
        ),
        (
            "a domain name beside the workgroup that exists",
            json!({ "customDomainName": "warehouse.example.com", "workgroupName": "domain-wg" }),
        ),
        (
            "a two-label domain name",
            json!({ "customDomainName": "dw.example" }),
        ),
        (
            "a domain name and a lifetime",
            json!({ "customDomainName": "dw.example.org", "durationSeconds": 1800 }),
        ),
    ] {
        let (status, body) = get_credentials(&router, request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ResourceNotFoundException"),
            "case {case:?}: got {status} with {body}"
        );
        assert_eq!(
            error_message(&body),
            CUSTOM_DOMAIN_NOT_LINKED,
            "case {case:?}: got {body}"
        );
    }
}

#[tokio::test]
async fn a_request_naming_neither_the_workgroup_nor_a_custom_domain_is_refused() {
    let router = emulator();
    for (case, request) in [
        ("an empty request", json!({})),
        ("only a database", json!({ "dbName": "dev" })),
        (
            "only a lifetime",
            json!({ "durationSeconds": DURATION_DEFAULT }),
        ),
    ] {
        let (status, body) = get_credentials(&router, request).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ResourceNotFoundException"),
            "case {case:?}: got {status} with {body}"
        );
        // The request named no workgroup, and the refusal is the same one a name that
        // resolves to nothing gets, with the absent value rendered where the name goes.
        assert_eq!(
            error_message(&body),
            workgroup_not_found("null"),
            "case {case:?}: got {body}"
        );
    }
}
