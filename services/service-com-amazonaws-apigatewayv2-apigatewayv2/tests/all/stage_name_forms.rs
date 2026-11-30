// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the `StageName` a `CreateStage` names a stage by, and for how
//! a `boolean` member of a request body is read.
//!
//! The rules these cases assert:
//!
//! * **A `StageName` within the window its shape documents is accepted, and the stage is
//!   stored and reported under the name as given.** `CreateStage$StageName` targets
//!   `StringWithLengthBetween1And128`, "A string with a length between [1-128]"
//!   (`smithy_query(query="shape", shape="StringWithLengthBetween1And128")`), which
//!   declares no pattern; beside the plain name form the API reference states ("Stage names
//!   can only contain alphanumeric characters, hyphens, and underscores") the service
//!   accepts the RESERVED name of the stage that serves an api's root, which is reserved
//!   without regard to case — so every case form of it is a name a stage is created under,
//!   while a name that only looks reserved is not one.
//! * **A name is an identity within its api**: two names differing in case are two stages,
//!   and a create naming a stage the api already holds is refused `409 ConflictException`
//!   with the sentence stating the name is taken, carrying the error type in the
//!   `x-amzn-errortype` header and leaving the stored stage as it was.
//! * **A create that carries no name at all — the member absent, or the empty string — is
//!   refused `400 BadRequestException` with the one sentence that states the
//!   requirement**, and stores nothing.
//! * **A `boolean` member of a request body carried as a JSON STRING names a boolean**: the
//!   spelling of true in any case names true and every other string names false, and the
//!   stored resource reports that boolean. A value that is no boolean and no string names
//!   no boolean and is refused.
//!
//! The rows vary what the rules generalise over: the form, case and length of the stage
//! name (including both published length bounds and one past the upper one), which member
//! carries the boolean and at which nesting level, which operation writes it, and the
//! spelling the boolean is carried in. The recorded case that filed the issue — a
//! `$Default` stage created under an HTTP api — is ONE row.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::api_lifecycle::{
    as_str, call, call_reading_headers, carries_nothing, emulator, error_code,
};

/// The published bounds of `StringWithLengthBetween1And128`, the shape
/// `CreateStage$StageName` targets.
const STAGE_NAME_LEN: (usize, usize) = (1, 128);

/// The sentence the service refuses a create that carries no stage name with.
const STAGE_NAME_NON_EMPTY: &str = "Stage name must be non-empty";

/// The sentence the service refuses a create naming a stage its api already holds with.
const STAGE_ALREADY_EXISTS: &str = "Stage already exists";

/// Create one HTTP api and answer its `ApiId`.
async fn http_api(emulator: &MultiServiceRouter, name: &str) -> String {
    let (status, created) = call(
        emulator,
        "POST",
        "/v2/apis",
        Some(json!({ "name": name, "protocolType": "HTTP" })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {name:?}: expected 201 from CreateApi, got {status} {created}"
    );
    as_str(&created, "apiId")
}

/// `POST /v2/apis/{api_id}/stages` with `body`.
async fn create_stage(
    emulator: &MultiServiceRouter,
    api_id: &str,
    body: Value,
) -> (u16, http::HeaderMap, Value) {
    call_reading_headers(
        emulator,
        "POST",
        &format!("/v2/apis/{api_id}/stages"),
        Some(body),
    )
    .await
}

/// `GET /v2/apis/{api_id}/stages/{stage_name}`.
async fn get_stage(emulator: &MultiServiceRouter, api_id: &str, stage_name: &str) -> (u16, Value) {
    call(
        emulator,
        "GET",
        &format!("/v2/apis/{api_id}/stages/{stage_name}"),
        None,
    )
    .await
}

/// Every `StageName` `GetStages` reports for `api_id`.
async fn stage_names(emulator: &MultiServiceRouter, api_id: &str) -> Vec<String> {
    let (status, page) = call(
        emulator,
        "GET",
        &format!("/v2/apis/{api_id}/stages"),
        None,
    )
    .await;
    assert_eq!(
        status, 200,
        "expected 200 from GetStages, got {status} {page}"
    );
    page["items"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|item| as_str(item, "stageName"))
        .collect()
}

/// RULE: a stage name within the documented window is accepted and the stage is stored and
/// reported under the name AS GIVEN — including every case form of the reserved name of the
/// stage that serves an api's root, each of which is a stage of its own.
#[tokio::test]
async fn a_stage_name_within_the_documented_window_is_created_under_the_name_as_given() {
    let emulator = emulator();
    let api_id = http_api(&emulator, "stage-name-forms").await;

    // The reserved name in four case forms, a plain name, a name carrying the other two
    // characters the plain form admits, and a name at each published length bound.
    let longest = "s".repeat(STAGE_NAME_LEN.1);
    let shortest = "s".repeat(STAGE_NAME_LEN.0);
    let rows: Vec<(&str, String)> = vec![
        ("the reserved name", "$default".to_string()),
        ("the reserved name capitalised", "$Default".to_string()),
        ("the reserved name in upper case", "$DEFAULT".to_string()),
        ("the reserved name in mixed case", "$dEfAuLt".to_string()),
        ("a plain name", "prod".to_string()),
        ("a name carrying a hyphen and an underscore", "pre-prod_v2".to_string()),
        ("a name at the lower length bound", shortest),
        ("a name at the upper length bound", longest),
    ];

    for (case, stage_name) in &rows {
        let (status, _headers, created) =
            create_stage(&emulator, &api_id, json!({ "stageName": stage_name })).await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateStage for {stage_name:?}, got {status} {created}"
        );
        assert_eq!(
            created.get("stageName").and_then(Value::as_str),
            Some(stage_name.as_str()),
            "case {case:?}: expected the StageName the request named, got {created}"
        );

        // Read the record back through the operation that reports it: nothing was echoed
        // from the request without going through the store.
        let (status, fetched) = get_stage(&emulator, &api_id, stage_name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetStage for {stage_name:?}, got {status} {fetched}"
        );
        assert_eq!(
            fetched.get("stageName").and_then(Value::as_str),
            Some(stage_name.as_str()),
            "case {case:?}: GetStage must report the stored StageName, got {fetched}"
        );
    }

    // Every one of them is a stage of its own, so the api holds as many stages as names
    // were created — the case forms included.
    let listed = stage_names(&emulator, &api_id).await;
    for (case, stage_name) in &rows {
        assert!(
            listed.contains(stage_name),
            "case {case:?}: expected GetStages to list {stage_name:?}, got {listed:?}"
        );
    }
    assert_eq!(
        listed.len(),
        rows.len(),
        "expected one stage per name created, got {listed:?}"
    );
}

/// RULE: a name outside the documented window, or outside the forms the service accepts, is
/// refused `400 BadRequestException` and stores nothing — the acceptance of the reserved
/// name's case forms does not make every name carrying its sigil a name.
#[tokio::test]
async fn a_stage_name_outside_the_accepted_forms_is_refused_as_a_bad_request() {
    let emulator = emulator();
    let api_id = http_api(&emulator, "stage-name-refusals").await;

    let past_the_bound = "s".repeat(STAGE_NAME_LEN.1 + 1);
    let rows: Vec<(&str, String)> = vec![
        ("one character past the upper length bound", past_the_bound),
        ("a name carrying a space", "pro d".to_string()),
        ("a name carrying a slash", "prod/v1".to_string()),
        (
            "a reserved-looking name the service does not reserve",
            "$latest".to_string(),
        ),
        (
            "the reserved name with a character appended",
            "$defaults".to_string(),
        ),
        ("the sigil alone", "$".to_string()),
    ];

    for (case, stage_name) in &rows {
        let (status, _headers, body) =
            create_stage(&emulator, &api_id, json!({ "stageName": stage_name })).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 from CreateStage for {stage_name:?}, got {status} {body}"
        );
        assert_eq!(
            error_code(&body),
            "BadRequestException",
            "case {case:?}: expected BadRequestException, got {body}"
        );
    }

    assert!(
        stage_names(&emulator, &api_id).await.is_empty(),
        "a refused CreateStage must store nothing, got {:?}",
        stage_names(&emulator, &api_id).await
    );
}

/// RULE: a create carrying no stage name at all — the member absent, or the empty string —
/// is refused `400 BadRequestException` with the one sentence that states the requirement,
/// and stores nothing.
#[tokio::test]
async fn a_create_carrying_no_stage_name_is_refused_with_the_stated_requirement() {
    let emulator = emulator();
    let api_id = http_api(&emulator, "nameless-stages").await;

    let rows: Vec<(&str, Value)> = vec![
        ("the member absent", json!({})),
        ("the empty string", json!({ "stageName": "" })),
        (
            "the member absent beside other members",
            json!({ "autoDeploy": true, "description": "nameless" }),
        ),
    ];

    for (case, body) in rows {
        let (status, _headers, answered) = create_stage(&emulator, &api_id, body).await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 from CreateStage, got {status} {answered}"
        );
        assert_eq!(
            error_code(&answered),
            "BadRequestException",
            "case {case:?}: expected BadRequestException, got {answered}"
        );
        assert_eq!(
            as_str(&answered, "message"),
            STAGE_NAME_NON_EMPTY,
            "case {case:?}: expected the sentence stating the requirement, got {answered}"
        );
    }

    assert!(
        stage_names(&emulator, &api_id).await.is_empty(),
        "a refused CreateStage must store nothing, got {:?}",
        stage_names(&emulator, &api_id).await
    );
}

/// RULE: a stage name is an identity within its api — a create naming a stage the api
/// already holds is refused `409 ConflictException`, carrying the error type in the
/// `x-amzn-errortype` header and leaving the stored stage untouched, while a name differing
/// from a held one only in case names a stage of its own.
#[tokio::test]
async fn a_stage_name_the_api_already_holds_is_refused_as_a_conflict() {
    let emulator = emulator();
    let api_id = http_api(&emulator, "duplicate-stages").await;

    let rows: Vec<(&str, String)> = vec![
        ("the reserved name", "$default".to_string()),
        ("the reserved name capitalised", "$Default".to_string()),
        ("a plain name", "prod".to_string()),
        (
            "a name at the upper length bound",
            "s".repeat(STAGE_NAME_LEN.1),
        ),
    ];

    for (case, stage_name) in &rows {
        let (status, _headers, created) = create_stage(
            &emulator,
            &api_id,
            json!({ "stageName": stage_name, "description": "the first one" }),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from the first CreateStage for {stage_name:?}, got \
             {status} {created}"
        );

        // The same name again, whatever else the second request carries.
        let (status, headers, refused) = create_stage(
            &emulator,
            &api_id,
            json!({
                "stageName": stage_name,
                "autoDeploy": true,
                "description": "the second one"
            }),
        )
        .await;
        assert_eq!(
            status, 409,
            "case {case:?}: expected 409 from the second CreateStage, got {status} {refused}"
        );
        assert_eq!(
            error_code(&refused),
            "ConflictException",
            "case {case:?}: expected ConflictException, got {refused}"
        );
        assert_eq!(
            as_str(&refused, "message"),
            STAGE_ALREADY_EXISTS,
            "case {case:?}: expected the sentence stating the name is taken, got {refused}"
        );
        let error_type = headers
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        assert!(
            error_type.contains("ConflictException"),
            "case {case:?}: expected the error type in the x-amzn-errortype header, got \
             {error_type:?}"
        );

        // The stage the api holds is still the one the FIRST create stored.
        let (status, fetched) = get_stage(&emulator, &api_id, stage_name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetStage, got {status} {fetched}"
        );
        assert_eq!(
            fetched.get("description").and_then(Value::as_str),
            Some("the first one"),
            "case {case:?}: a refused duplicate must not rewrite the stored stage, got {fetched}"
        );
        assert!(
            carries_nothing(&fetched, "autoDeploy"),
            "case {case:?}: a refused duplicate must not rewrite the stored stage, got {fetched}"
        );
    }

    // And exactly one stage per name: nothing was created twice under one name.
    let listed = stage_names(&emulator, &api_id).await;
    assert_eq!(
        listed.len(),
        rows.len(),
        "expected one stage per name, got {listed:?}"
    );
}

/// RULE: a `boolean` member of a request body carried as a JSON string names a boolean —
/// the spelling of true in any case names true, every other string names false — and the
/// stored resource reports that boolean, whichever operation wrote it and at whatever
/// nesting level the body carried it.
#[tokio::test]
async fn a_boolean_member_carried_as_a_string_names_a_boolean() {
    let emulator = emulator();
    // One api per group of rows: an api's stage quota is smaller than the rows of two
    // groups together, and the quota is not what these cases are about.
    let api_id = http_api(&emulator, "boolean-spellings").await;
    let nested_api_id = http_api(&emulator, "nested-boolean-spellings").await;

    // (case, the value `autoDeploy` carries, the boolean the stored stage must report)
    let rows: Vec<(&str, Value, bool)> = vec![
        ("a JSON boolean", json!(true), true),
        ("a JSON boolean, false", json!(false), false),
        ("the spelling of true", json!("true"), true),
        ("the spelling of true in upper case", json!("TRUE"), true),
        ("the spelling of true in mixed case", json!("True"), true),
        ("the spelling of false", json!("false"), false),
        ("a word that is no boolean spelling", json!("yes"), false),
        ("the empty string", json!(""), false),
    ];

    for (index, (case, carried, expected)) in rows.iter().enumerate() {
        let stage_name = format!("auto-{index}");
        let (status, _headers, created) = create_stage(
            &emulator,
            &api_id,
            json!({ "stageName": stage_name, "autoDeploy": carried }),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateStage, got {status} {created}"
        );
        assert_eq!(
            created.get("autoDeploy").and_then(Value::as_bool),
            Some(*expected),
            "case {case:?}: expected AutoDeploy {expected}, got {created}"
        );

        let (status, fetched) = get_stage(&emulator, &api_id, &stage_name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetStage, got {status} {fetched}"
        );
        assert_eq!(
            fetched.get("autoDeploy").and_then(Value::as_bool),
            Some(*expected),
            "case {case:?}: GetStage must report the stored AutoDeploy, got {fetched}"
        );
    }

    // The same reading one level down, in the settings block a stage carries.
    for (index, (case, carried, expected)) in rows.iter().enumerate() {
        let stage_name = format!("metrics-{index}");
        let (status, _headers, created) = create_stage(
            &emulator,
            &nested_api_id,
            json!({
                "stageName": stage_name,
                "defaultRouteSettings": { "detailedMetricsEnabled": carried }
            }),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateStage, got {status} {created}"
        );
        let (status, fetched) = get_stage(&emulator, &nested_api_id, &stage_name).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetStage, got {status} {fetched}"
        );
        assert_eq!(
            fetched["defaultRouteSettings"]
                .get("detailedMetricsEnabled")
                .and_then(Value::as_bool),
            Some(*expected),
            "case {case:?}: expected DetailedMetricsEnabled {expected}, got {fetched}"
        );
    }

    // And on another operation's own boolean member, read back through the operation that
    // reports the api.
    for (index, (case, carried, expected)) in rows.iter().enumerate() {
        let (status, created) = call(
            &emulator,
            "POST",
            "/v2/apis",
            Some(json!({
                "name": format!("endpoint-{index}"),
                "protocolType": "HTTP",
                "disableExecuteApiEndpoint": carried
            })),
        )
        .await;
        assert_eq!(
            status, 201,
            "case {case:?}: expected 201 from CreateApi, got {status} {created}"
        );
        let created_api = as_str(&created, "apiId");
        let (status, fetched) = call(&emulator, "GET", &format!("/v2/apis/{created_api}"), None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from GetApi, got {status} {fetched}"
        );
        assert_eq!(
            fetched.get("disableExecuteApiEndpoint").and_then(Value::as_bool),
            Some(*expected),
            "case {case:?}: expected DisableExecuteApiEndpoint {expected}, got {fetched}"
        );
    }
}

/// RULE: a value that is neither a boolean nor a string names no boolean, so the request is
/// refused 400 and stores nothing.
#[tokio::test]
async fn a_boolean_member_carrying_no_boolean_and_no_string_is_refused() {
    let emulator = emulator();
    let api_id = http_api(&emulator, "boolean-refusals").await;

    let rows: Vec<(&str, Value)> = vec![
        ("a number", json!(1)),
        ("a list", json!(["true"])),
        ("an object", json!({ "value": true })),
    ];

    for (case, carried) in rows {
        let (status, _headers, body) = create_stage(
            &emulator,
            &api_id,
            json!({ "stageName": "refused", "autoDeploy": carried }),
        )
        .await;
        assert_eq!(
            status, 400,
            "case {case:?}: expected 400 from CreateStage, got {status} {body}"
        );
    }

    assert!(
        stage_names(&emulator, &api_id).await.is_empty(),
        "a refused CreateStage must store nothing, got {:?}",
        stage_names(&emulator, &api_id).await
    );
}
