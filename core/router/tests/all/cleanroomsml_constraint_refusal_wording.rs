// SPDX-License-Identifier: CC0-1.0

//! How Clean Rooms ML words a request its modelled input constraints refuse.
//!
//! RULE: a constraint violation is reported WITHOUT the value that broke it. Every clause of
//! the report names the position in the request and the requirement that position has to
//! satisfy — `Value at '<member path>' failed to satisfy constraint: <requirement>` — whichever
//! member broke a constraint and whichever class it broke, so neither the value a present
//! member submitted nor the `null` the framework writes for an absent one appears in the
//! message. The envelope (`<N> validation error(s) detected: `), the member paths, the
//! requirements and the modelled code (`ValidationException`, HTTP 400) are unchanged: the only
//! half this service drops is the value.
//!
//! The rows differ along what the rule generalises over: which operation is called (two job
//! starts and a list), which member broke a constraint (a top-level one, one nested in a
//! structure, one bound to a query string, and a map), which constraint class it broke
//! (`@length` floor and ceiling, `@range` floor and ceiling, `@pattern`, `@required` and a
//! collection's `@length`), and how many clauses one report carries.
//!
//! This suite lives beside the other Clean Rooms ML suites here rather than in that crate's own
//! `tests/`, which still declares each suite by hand.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The region every request below is signed for.
const REGION: &str = "us-west-2";

/// The account every ARN below names.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// `NameString`'s `@length(min: 1, max: 63)`
/// (`smithy_query(query="shape", shape="NameString")`), spelled out rather than imported so a
/// wrong bound in the service fails here.
const MAX_NAME: usize = 63;

/// `ResourceDescription`'s `@length(max: 255)`
/// (`smithy_query(query="shape", shape="ResourceDescription")`).
const MAX_DESCRIPTION: usize = 255;

/// `AudienceSizeValue`'s `@range(min: 1, max: 20000000)`
/// (`smithy_query(query="shape", shape="AudienceSize")`).
const MIN_AUDIENCE_SIZE: i64 = 1;
const MAX_AUDIENCE_SIZE: i64 = 20_000_000;

/// `MaxResults`' `@range(min: 1, max: 100)` on the audience-export-job list
/// (`smithy_query(query="operation", operation="ListAudienceExportJobs")`).
const MIN_MAX_RESULTS: i64 = 1;
const MAX_MAX_RESULTS: i64 = 100;

/// `TagMap`'s `@length(min: 0, max: 200)` (`smithy_query(query="shape", shape="TagMap")`).
const MAX_TAGS: usize = 200;

/// One emulator carrying Clean Rooms ML over one engine, exactly as the production router
/// builds it.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cleanroomsml_awsstarkcontrolservice::EmulatedService::new(engine),
    );
    router
}

/// One restJson1 call to Clean Rooms ML, answered with the HTTP status and the JSON body. The
/// SigV4 credential scope is both the routing key and the region the service resolves its
/// resources under.
async fn call(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let host = format!("cleanrooms-ml.{REGION}.amazonaws.com");
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/cleanrooms-ml/\
                 aws4_request, SignedHeaders=host, Signature=abc"
            ),
        );
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let bytes = response.into_body();
    let parsed = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The wire error code of a failure body (`__type`, possibly namespace-qualified).
fn error_code(payload: &Value) -> String {
    payload
        .get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// The `message` of a failure body.
fn error_message(payload: &Value) -> String {
    payload
        .get("message")
        .or_else(|| payload.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// A `ConfiguredAudienceModelArn` of this endpoint, matching that shape's own pattern: a job
/// start whose reference names no such resource is refused by the authorization gate ahead of
/// validation, so every generation-job row below carries one that does.
fn configured_audience_model_arn() -> String {
    format!("arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:configured-audience-model/model-1")
}

/// An `AudienceGenerationJobArn` matching that shape's own pattern.
fn audience_generation_job_arn() -> String {
    format!("arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:audience-generation-job/job-1")
}

/// An `IamRoleArn` matching `^arn:aws[-a-z]*:iam::[0-9]{12}:role/.+$`.
fn role_arn() -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/CleanRoomsMLRole")
}

/// A `StartAudienceExportJob` body every member of which is inside its constraints; a row
/// replaces exactly one member, or removes one.
fn export_job_body() -> Value {
    json!({
        "name": "export-job",
        "audienceGenerationJobArn": audience_generation_job_arn(),
        "audienceSize": {"type": "ABSOLUTE", "value": 1_000},
    })
}

/// The same for `StartAudienceGenerationJob`.
fn generation_job_body() -> Value {
    json!({
        "name": "generation-job",
        "configuredAudienceModelArn": configured_audience_model_arn(),
        "seedAudience": {"roleArn": role_arn()},
    })
}

/// That body with `member` replaced by `value`.
fn with(mut body: Value, member: &str, value: Value) -> Value {
    body.as_object_mut()
        .expect("a JSON object body")
        .insert(member.to_owned(), value);
    body
}

/// That body with `member` removed, for the rows about a member that was not sent at all.
fn without(mut body: Value, member: &str) -> Value {
    body.as_object_mut()
        .expect("a JSON object body")
        .remove(member);
    body
}

/// One request, and the one clause its report has to carry.
struct Row {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    /// The dotted member path the clause names.
    member: &'static str,
    /// The requirement the clause states for it.
    requirement: String,
}

/// The requests this rule is asserted over, one per (operation, member, constraint class).
fn rows() -> Vec<Row> {
    let over_long_name = "n".repeat(MAX_NAME + 1);
    let over_long_description = "d".repeat(MAX_DESCRIPTION + 1);
    // 201 tags: one more than `TagMap` admits, each key inside `TagKey`'s own bounds.
    let too_many_tags: Value = (0..=MAX_TAGS)
        .map(|index| (format!("key-{index}"), Value::from("v")))
        .collect::<serde_json::Map<String, Value>>()
        .into();
    let export = "/audience-export-job".to_string();
    let generation = "/audience-generation-job".to_string();
    vec![
        Row {
            case: "StartAudienceExportJob: name longer than NameString admits",
            method: "POST",
            path: export.clone(),
            body: Some(with(
                export_job_body(),
                "name",
                Value::from(over_long_name.clone()),
            )),
            member: "name",
            requirement: format!("Member must have length less than or equal to {MAX_NAME}"),
        },
        Row {
            case: "StartAudienceExportJob: empty name",
            method: "POST",
            path: export.clone(),
            body: Some(with(export_job_body(), "name", Value::from(""))),
            member: "name",
            requirement: "Member must have length greater than or equal to 1".to_string(),
        },
        Row {
            case: "StartAudienceExportJob: no name at all",
            method: "POST",
            path: export.clone(),
            body: Some(without(export_job_body(), "name")),
            member: "name",
            requirement: "Member must not be null".to_string(),
        },
        Row {
            case: "StartAudienceExportJob: description longer than ResourceDescription admits",
            method: "POST",
            path: export.clone(),
            body: Some(with(
                export_job_body(),
                "description",
                Value::from(over_long_description),
            )),
            member: "description",
            requirement: format!(
                "Member must have length less than or equal to {MAX_DESCRIPTION}"
            ),
        },
        Row {
            case: "StartAudienceExportJob: an ARN of another resource kind",
            method: "POST",
            path: export.clone(),
            body: Some(with(
                export_job_body(),
                "audienceGenerationJobArn",
                Value::from(format!(
                    "arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:audience-model/not-a-job"
                )),
            )),
            member: "audienceGenerationJobArn",
            requirement: "Member must satisfy regular expression pattern: \
                          arn:aws[-a-z]*:cleanrooms-ml:[-a-z0-9]+:[0-9]{12}:\
                          audience-generation-job/[-a-zA-Z0-9_/.]+"
                .to_string(),
        },
        Row {
            case: "StartAudienceExportJob: audience size under its range",
            method: "POST",
            path: export.clone(),
            body: Some(with(
                export_job_body(),
                "audienceSize",
                json!({"type": "ABSOLUTE", "value": MIN_AUDIENCE_SIZE - 1}),
            )),
            member: "audienceSize.value",
            requirement: format!(
                "Member must have value greater than or equal to {MIN_AUDIENCE_SIZE}"
            ),
        },
        Row {
            case: "StartAudienceExportJob: audience size over its range",
            method: "POST",
            path: export,
            body: Some(with(
                export_job_body(),
                "audienceSize",
                json!({"type": "PERCENTAGE", "value": MAX_AUDIENCE_SIZE + 1}),
            )),
            member: "audienceSize.value",
            requirement: format!(
                "Member must have value less than or equal to {MAX_AUDIENCE_SIZE}"
            ),
        },
        Row {
            case: "StartAudienceGenerationJob: name longer than NameString admits",
            method: "POST",
            path: generation.clone(),
            body: Some(with(
                generation_job_body(),
                "name",
                Value::from(over_long_name),
            )),
            member: "name",
            requirement: format!("Member must have length less than or equal to {MAX_NAME}"),
        },
        Row {
            case: "StartAudienceGenerationJob: a role ARN naming something other than a role",
            method: "POST",
            path: generation.clone(),
            body: Some(with(
                generation_job_body(),
                "seedAudience",
                json!({"roleArn": format!("arn:aws:iam::{ACCOUNT}:user/not-a-role")}),
            )),
            member: "seedAudience.roleArn",
            requirement: "Member must satisfy regular expression pattern: \
                          arn:aws[-a-z]*:iam::[0-9]{12}:role/.+"
                .to_string(),
        },
        Row {
            case: "StartAudienceGenerationJob: no seed audience at all",
            method: "POST",
            path: generation.clone(),
            body: Some(without(generation_job_body(), "seedAudience")),
            member: "seedAudience",
            requirement: "Member must not be null".to_string(),
        },
        Row {
            case: "StartAudienceGenerationJob: more tags than TagMap admits",
            method: "POST",
            path: generation,
            body: Some(with(generation_job_body(), "tags", too_many_tags)),
            member: "tags",
            requirement: format!("Member must have length less than or equal to {MAX_TAGS}"),
        },
        Row {
            case: "ListAudienceExportJobs: a page size under its range",
            method: "GET",
            path: format!("/audience-export-job?maxResults={}", MIN_MAX_RESULTS - 1),
            body: None,
            member: "maxResults",
            requirement: format!(
                "Member must have value greater than or equal to {MIN_MAX_RESULTS}"
            ),
        },
        Row {
            case: "ListAudienceExportJobs: a page size over its range",
            method: "GET",
            path: format!("/audience-export-job?maxResults={}", MAX_MAX_RESULTS + 1),
            body: None,
            member: "maxResults",
            requirement: format!("Member must have value less than or equal to {MAX_MAX_RESULTS}"),
        },
    ]
}

#[tokio::test]
async fn a_refused_member_is_reported_without_the_value_that_broke_its_constraint() {
    let router = emulator();

    for Row {
        case,
        method,
        path,
        body,
        member,
        requirement,
    } in rows()
    {
        let (status, payload) = call(&router, method, &path, body).await;

        assert_eq!(
            status, 400,
            "case {case:?}: expected HTTP 400, got {status} {payload}"
        );
        assert_eq!(
            error_code(&payload),
            "ValidationException",
            "case {case:?}: expected the modelled input refusal, got {payload}"
        );
        let expected = format!(
            "1 validation error detected: Value at '{member}' failed to satisfy constraint: \
             {requirement}"
        );
        let actual = error_message(&payload);
        assert_eq!(
            actual, expected,
            "case {case:?}: expected {expected:?}, got {actual:?}"
        );
        assert!(
            !actual.contains("Value '") && !actual.contains("Value null"),
            "case {case:?}: no clause states a value, got {actual:?}"
        );
    }
}

#[tokio::test]
async fn every_clause_of_one_report_is_stated_without_a_value() {
    let router = emulator();
    // One request breaking two constraints at once, in two classes: a name over its ceiling
    // and an ARN outside its pattern.
    let body = with(
        with(
            export_job_body(),
            "name",
            Value::from("n".repeat(MAX_NAME + 1)),
        ),
        "audienceGenerationJobArn",
        Value::from(format!(
            "arn:aws:cleanrooms-ml:{REGION}:{ACCOUNT}:audience-model/not-a-job"
        )),
    );
    let case = "two broken constraints in one request";

    let (status, payload) = call(&router, "POST", "/audience-export-job", Some(body)).await;

    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} {payload}"
    );
    let actual = error_message(&payload);
    assert!(
        actual.starts_with("2 validation errors detected: "),
        "case {case:?}: expected the envelope to count two clauses, got {actual:?}"
    );
    for clause in [
        format!(
            "Value at 'name' failed to satisfy constraint: Member must have length less than \
             or equal to {MAX_NAME}"
        ),
        "Value at 'audienceGenerationJobArn' failed to satisfy constraint: Member must \
         satisfy regular expression pattern: arn:aws[-a-z]*:cleanrooms-ml:[-a-z0-9]+:\
         [0-9]{12}:audience-generation-job/[-a-zA-Z0-9_/.]+"
            .to_string(),
    ] {
        assert!(
            actual.contains(&clause),
            "case {case:?}: expected a clause {clause:?}, got {actual:?}"
        );
    }
    assert!(
        !actual.contains("Value '") && !actual.contains("Value null"),
        "case {case:?}: no clause states a value, got {actual:?}"
    );
}

#[tokio::test]
async fn a_request_inside_every_constraint_is_not_refused() {
    let router = emulator();
    // The value half is all that changed: a request whose members are inside their
    // constraints still reaches the operation itself, which is a scaffold stub with its own
    // issue and answers the 501 that says so.
    for (case, path, body) in [
        (
            "StartAudienceExportJob",
            "/audience-export-job",
            export_job_body(),
        ),
        (
            "StartAudienceGenerationJob",
            "/audience-generation-job",
            generation_job_body(),
        ),
    ] {
        let (status, payload) = call(&router, "POST", path, Some(body)).await;

        assert_eq!(
            status, 501,
            "case {case:?}: expected the call to reach the operation itself, got {status} \
             {payload}"
        );
        assert_eq!(
            error_code(&payload),
            "NotImplemented",
            "case {case:?}: expected the scaffold's own answer, got {payload}"
        );
    }
}
