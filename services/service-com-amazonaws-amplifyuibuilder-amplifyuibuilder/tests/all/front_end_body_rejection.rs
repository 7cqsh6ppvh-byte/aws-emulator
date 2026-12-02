// SPDX-License-Identifier: CC0-1.0

//! How this service refuses a request BODY carrying a value outside the set the model
//! declares for the member it sits on.
//!
//! The RULE under test: a value outside an ENUM's value set inside the request body is
//! refused by AmplifyUIBuilder's REST front end, which validates the body against the shape
//! ahead of the modelled error channel — as an untyped HTTP 400 that names no error type
//! and carries NO top-level message, whose body is that front end's own envelope:
//!
//! ```json
//! {"errors":{"message":"One or more request parameters were not valid",
//!            "fields":{"<the input member the body is bound to>":{
//!                "message":"Could not match the intersection against every type. Issues: \
//!                           <compact JSON array, one entry per offending member>",
//!                "value":<that member exactly as the client sent it>}}}}
//! ```
//!
//! and whose issue entries are keyed by each offending member's full dotted path, stating
//! `should be one of the following; [...]` over the values the member's target enum
//! declares, beside the value the request carried.
//!
//! The rows span what the rule generalises over: the OPERATION (and so the input member the
//! body is bound to), the DEPTH of the offending member (a member of the payload, a member
//! of a nested structure, a member reached through a map entry), the SIZE of the value set
//! (one value, two, three, seventeen), and the NUMBER of offending members in one body. The
//! recorded case — `StartCodegenJob` with `genericDataSchema.dataSourceType` outside its
//! one declared value — is the first row.
//!
//! Its boundaries are tested too: every value each of those enums DOES declare is accepted,
//! so a row is refused for its value and not for its member; a refused request stores
//! nothing; and the refusal classes this front end does not word — a value outside a
//! `@length` or `@pattern` bound, and an enum bound to the URI rather than to the body —
//! keep the `InvalidParameterException` wording this service answers every other invalid
//! input value with.
//!
//! Each suite in this crate carries its own request harness, so this one does too.

use std::collections::BTreeSet;
use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_amplifyuibuilder_amplifyuibuilder::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 credential scope naming this service: it is what routes a request here.
const SIGNED_FOR_AMPLIFYUIBUILDER: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/amplifyuibuilder/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The app and backend environment every case addresses. `AppId` is `@length(min: 1,
/// max: 20)` with pattern `^d[a-z0-9]+$` (`smithy_query(query="shape",shape="AppId")`).
const APP_ID: &str = "d1234abcd";
const ENVIRONMENT: &str = "staging";

/// The response header restJson1 resolves an error shape from. It must be absent from
/// every refusal this service answers.
const ERROR_TYPE_HEADER: &str = "x-amzn-errortype";

/// The fixed text of the envelope: the sentence it states for the request as a whole, what
/// a rejected field states ahead of its issue array, and what one issue states ahead of the
/// values its member admits.
const PARAMETERS_NOT_VALID: &str = "One or more request parameters were not valid";
const ISSUES_PREFIX: &str = "Could not match the intersection against every type. Issues: ";
const ONE_OF_PREFIX: &str = "should be one of the following; ";

/// The value sets the rows below step outside of, each from the model
/// (`smithy_query(query="shape",shape="CodegenJobGenericDataSourceType,JSModule,JSScript,FormActionType,FormDataSourceType,LabelDecorator,FormButtonsPosition,CodegenGenericDataFieldDataType,TokenProviders")`).
const DATA_SOURCE_TYPES: &[&str] = &["DataStore"];
const JS_MODULES: &[&str] = &["es2020", "esnext"];
const JS_SCRIPTS: &[&str] = &["jsx", "tsx", "js"];
const FORM_ACTION_TYPES: &[&str] = &["create", "update"];
const FORM_DATA_SOURCE_TYPES: &[&str] = &["DataStore", "Custom"];
const LABEL_DECORATORS: &[&str] = &["required", "optional", "none"];
const FORM_BUTTON_POSITIONS: &[&str] = &["top", "bottom", "top_and_bottom"];
const FIELD_DATA_TYPES: &[&str] = &[
    "ID",
    "String",
    "Int",
    "Float",
    "AWSDate",
    "AWSTime",
    "AWSDateTime",
    "AWSTimestamp",
    "AWSEmail",
    "AWSURL",
    "AWSIPAddress",
    "Boolean",
    "AWSJSON",
    "AWSPhone",
    "Enum",
    "Model",
    "NonModel",
];
const TOKEN_PROVIDERS: &[&str] = &["figma"];

/// The published maximum length of `FormName` / `ComponentName`
/// (`smithy_query(query="shape",shape="FormName")`), for the boundary row that steps
/// outside a `@length` bound instead of a value set.
const NAME_MAX_LENGTH: usize = 255;

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status, the JSON body, and the error-type header.
struct Answer {
    status: u16,
    body: Value,
    error_type_header: Option<String>,
}

impl Answer {
    /// The resource id the answer carries, or the empty string.
    fn id(&self) -> String {
        self.body["id"].as_str().unwrap_or_default().to_string()
    }

    /// The `message` a client reads off the answer, in either spelling a JSON error body
    /// uses, or the empty string when it carries none.
    fn message(&self) -> &str {
        ["message", "Message"]
            .iter()
            .find_map(|member| self.body[*member].as_str())
            .unwrap_or_default()
    }

    /// Whether the answer names an error type anywhere a client would read one.
    fn names_an_error_type(&self) -> bool {
        self.error_type_header.is_some()
            || ["__type", "code", "Code"]
                .iter()
                .any(|member| self.body[*member].is_string())
    }

    /// The rejected fields the envelope names, or `Null` when it carries no envelope.
    fn rejected_fields(&self) -> &Value {
        &self.body["errors"]["fields"]
    }

    /// The issue array the rejected field `field` states, parsed out of its message.
    fn issues(&self, field: &str) -> Value {
        let message = self.rejected_fields()[field]["message"]
            .as_str()
            .unwrap_or_else(|| panic!("field {field:?} must carry a message, got {:?}", self.body));
        let array = message.strip_prefix(ISSUES_PREFIX).unwrap_or_else(|| {
            panic!("field {field:?} must state its issues, got {message:?}")
        });
        serde_json::from_str(array)
            .unwrap_or_else(|error| panic!("the issues must be JSON ({error}): {array:?}"))
    }

    /// The dotted member paths the issues of `field` are keyed by.
    fn issue_paths(&self, field: &str) -> BTreeSet<String> {
        self.issues(field)
            .as_array()
            .unwrap_or_else(|| panic!("the issues of {field:?} must be an array"))
            .iter()
            .flat_map(|issue| {
                issue
                    .as_object()
                    .map(|entry| entry.keys().cloned().collect::<Vec<String>>())
                    .unwrap_or_default()
            })
            .collect()
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "amplifyuibuilder.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_AMPLIFYUIBUILDER);
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_type_header = response
        .headers()
        .get(ERROR_TYPE_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|error| {
            panic!(
                "{method} {uri} answered a body that is not JSON ({error}): {:?}",
                String::from_utf8_lossy(&bytes)
            )
        })
    };
    Answer {
        status,
        body,
        error_type_header,
    }
}

fn collection_uri(collection: &str) -> String {
    format!("/app/{APP_ID}/environment/{ENVIRONMENT}/{collection}")
}

/// The smallest `StartCodegenJobData` the model admits, with `react` carrying whatever the
/// case supplies: `renderConfig` is its only `@required` member.
fn codegen_job_data(react: Value) -> Value {
    json!({"renderConfig": {"react": react}})
}

/// A `CodegenJobGenericDataSchema` with one model and one field, with `data_source_type` and
/// the field's `data_type` left to the case. Every member of the shape, of
/// `CodegenGenericDataModel` and of `CodegenGenericDataField` is `@required`, so this is the
/// smallest schema that carries a model.
fn generic_data_schema(data_source_type: &str, data_type: &str) -> Value {
    json!({
        "dataSourceType": data_source_type,
        "models": {
            "Note": {
                "fields": {
                    "id": {
                        "dataType": data_type,
                        "dataTypeValue": "ID",
                        "required": true,
                        "readOnly": false,
                        "isArray": false,
                    }
                },
                "primaryKeys": ["id"],
            }
        },
        "enums": {},
        "nonModels": {},
    })
}

/// A `StartCodegenJobData` carrying that schema.
fn codegen_job_with_schema(data_source_type: &str, data_type: &str) -> Value {
    let mut data = codegen_job_data(json!({}));
    data["genericDataSchema"] = generic_data_schema(data_source_type, data_type);
    data
}

/// The smallest `CreateFormData` the model admits, under `name`: every member below is
/// `@required`. An entity name this service accepts starts with an upper-case letter.
fn form_data(name: &str) -> Value {
    json!({
        "name": name,
        "formActionType": "create",
        "dataType": {"dataSourceType": "DataStore", "dataTypeName": "Post"},
        "fields": {},
        "style": {},
        "sectionalElements": {},
        "schemaVersion": "1.0",
    })
}

/// That payload with `member` replaced by `value`.
fn form_data_with(name: &str, member: &str, value: Value) -> Value {
    let mut data = form_data(name);
    data[member] = value;
    data
}

/// One request whose body carries a value outside an enum's value set.
struct Row {
    /// What the row varies, for the assertion messages.
    label: &'static str,
    method: &'static str,
    uri: String,
    payload: Value,
    /// The top-level input member the body is bound to, which the envelope keys the
    /// rejected field by.
    field: &'static str,
    /// The dotted path of the offending member, which its issue is keyed by.
    path: String,
    /// The values the member's target enum declares, as the model declares them.
    admitted: &'static [&'static str],
    /// The value the request carried.
    sent: &'static str,
}

/// Every row: one offending member per request, spanning the operations, the depths and the
/// value-set sizes the rule generalises over.
fn rows() -> Vec<Row> {
    let jobs = collection_uri("codegen-jobs");
    let forms = collection_uri("forms");
    vec![
        // The recorded case: the one-value enum of a nested structure of the payload.
        Row {
            label: "a dataSourceType outside its one declared value",
            method: "POST",
            uri: jobs.clone(),
            payload: codegen_job_with_schema("Relational", "ID"),
            field: "codegenJobToCreate",
            path: "codegenJobToCreate.genericDataSchema.dataSourceType".to_string(),
            admitted: DATA_SOURCE_TYPES,
            sent: "Relational",
        },
        Row {
            label: "a two-value enum inside a union variant of the payload",
            method: "POST",
            uri: jobs.clone(),
            payload: codegen_job_data(json!({"module": "commonjs"})),
            field: "codegenJobToCreate",
            path: "codegenJobToCreate.renderConfig.react.module".to_string(),
            admitted: JS_MODULES,
            sent: "commonjs",
        },
        Row {
            label: "a three-value enum inside a union variant of the payload",
            method: "POST",
            uri: jobs.clone(),
            payload: codegen_job_data(json!({"script": "vue"})),
            field: "codegenJobToCreate",
            path: "codegenJobToCreate.renderConfig.react.script".to_string(),
            admitted: JS_SCRIPTS,
            sent: "vue",
        },
        Row {
            label: "a seventeen-value enum reached through two map entries",
            method: "POST",
            uri: jobs.clone(),
            payload: codegen_job_with_schema("DataStore", "Decimal"),
            field: "codegenJobToCreate",
            path: "codegenJobToCreate.genericDataSchema.models.Note.member.fields.id.member\
                   .dataType"
                .to_string(),
            admitted: FIELD_DATA_TYPES,
            sent: "Decimal",
        },
        Row {
            label: "a member of another operation's payload",
            method: "POST",
            uri: forms.clone(),
            payload: form_data_with("Rejected", "formActionType", json!("destroy")),
            field: "formToCreate",
            path: "formToCreate.formActionType".to_string(),
            admitted: FORM_ACTION_TYPES,
            sent: "destroy",
        },
        Row {
            label: "a member of a nested structure of that payload",
            method: "POST",
            uri: forms.clone(),
            payload: form_data_with(
                "Rejected",
                "dataType",
                json!({"dataSourceType": "Elsewhere", "dataTypeName": "Post"}),
            ),
            field: "formToCreate",
            path: "formToCreate.dataType.dataSourceType".to_string(),
            admitted: FORM_DATA_SOURCE_TYPES,
            sent: "Elsewhere",
        },
        Row {
            label: "an optional member of that payload",
            method: "POST",
            uri: forms.clone(),
            payload: form_data_with("Rejected", "labelDecorator", json!("sometimes")),
            field: "formToCreate",
            path: "formToCreate.labelDecorator".to_string(),
            admitted: LABEL_DECORATORS,
            sent: "sometimes",
        },
        Row {
            label: "a member of an optional nested structure of that payload",
            method: "POST",
            uri: forms,
            payload: form_data_with("Rejected", "cta", json!({"position": "left"})),
            field: "formToCreate",
            path: "formToCreate.cta.position".to_string(),
            admitted: FORM_BUTTON_POSITIONS,
            sent: "left",
        },
    ]
}

/// The issue entry a row expects: the offending member's dotted path, the values it admits
/// and the value that was sent.
fn expected_issue(row: &Row) -> Value {
    let admitted: Vec<String> = row.admitted.iter().map(|value| format!("'{value}'")).collect();
    json!([{
        row.path.clone(): {
            "message": format!("{ONE_OF_PREFIX}[{}]", admitted.join(", ")),
            "value": row.sent,
        }
    }])
}

/// Every row is refused as the front end refuses a body it will not accept: an untyped
/// HTTP 400 with no message a client can read, and the `errors` envelope naming the field,
/// the member, what it admits and what was sent.
#[tokio::test]
async fn a_body_value_outside_its_enum_is_refused_in_the_front_ends_envelope() {
    let router = emulator();

    for row in rows() {
        let answer = call(&router, row.method, &row.uri, Some(row.payload.clone())).await;
        let label = row.label;
        assert_eq!(
            answer.status, 400,
            "case {label:?}: a body outside the modelled shape must be refused with HTTP 400, \
             got {} with {:?}",
            answer.status, answer.body
        );
        assert!(
            !answer.names_an_error_type(),
            "case {label:?}: the refusal must name no error type, got header {:?} and body {:?}",
            answer.error_type_header,
            answer.body
        );
        assert_eq!(
            answer.message(),
            "",
            "case {label:?}: the refusal must carry no message a client reads, got {:?}",
            answer.body
        );
        assert_eq!(
            answer.body["errors"]["message"],
            json!(PARAMETERS_NOT_VALID),
            "case {label:?}: the envelope must state the fixed sentence, got {:?}",
            answer.body
        );
        let fields = answer
            .rejected_fields()
            .as_object()
            .unwrap_or_else(|| panic!("case {label:?}: expected an errors envelope, got {:?}", answer.body));
        assert_eq!(
            fields.keys().collect::<Vec<&String>>(),
            vec![row.field],
            "case {label:?}: the envelope must name the input member the body is bound to, got \
             {fields:?}"
        );
        let issues = answer.issues(row.field);
        let expected = expected_issue(&row);
        assert_eq!(
            issues, expected,
            "case {label:?}: expected the issues {expected:?}, got {issues:?}"
        );
        assert_eq!(
            answer.rejected_fields()[row.field]["value"],
            row.payload,
            "case {label:?}: the field must echo the member as sent ({:?}), got {:?}",
            row.payload,
            answer.rejected_fields()[row.field]["value"]
        );
        assert!(
            answer.id().is_empty(),
            "case {label:?}: a refused request must mint nothing, got {:?}",
            answer.body
        );
    }
}

/// Several offending members in one body: one issue each, all under the one field the body
/// is bound to.
#[tokio::test]
async fn every_offending_member_of_one_body_is_its_own_issue() {
    let router = emulator();

    let mut data = codegen_job_data(json!({"module": "commonjs", "script": "vue"}));
    data["genericDataSchema"] = generic_data_schema("Relational", "Decimal");
    let answer = call(
        &router,
        "POST",
        &collection_uri("codegen-jobs"),
        Some(data.clone()),
    )
    .await;

    assert_eq!(
        answer.status, 400,
        "a body with four offending members must be refused with HTTP 400, got {} with {:?}",
        answer.status, answer.body
    );
    let expected: BTreeSet<String> = [
        "codegenJobToCreate.renderConfig.react.module",
        "codegenJobToCreate.renderConfig.react.script",
        "codegenJobToCreate.genericDataSchema.dataSourceType",
        "codegenJobToCreate.genericDataSchema.models.Note.member.fields.id.member.dataType",
    ]
    .iter()
    .map(|path| path.to_string())
    .collect();
    let actual = answer.issue_paths("codegenJobToCreate");
    assert_eq!(
        actual, expected,
        "every offending member must be stated once: expected {expected:?}, got {actual:?}"
    );
    let fields = answer
        .rejected_fields()
        .as_object()
        .unwrap_or_else(|| panic!("expected an errors envelope, got {:?}", answer.body));
    assert_eq!(
        fields.len(),
        1,
        "every member sits under the one field the body is bound to, got {fields:?}"
    );
    assert_eq!(
        answer.rejected_fields()["codegenJobToCreate"]["value"],
        data,
        "the field must echo the body as sent, got {:?}",
        answer.rejected_fields()["codegenJobToCreate"]["value"]
    );
}

/// The same rule on an UPDATE, whose payload is bound to a different input member: the field
/// the envelope names is that member, not the operation.
#[tokio::test]
async fn an_update_names_the_member_its_own_payload_is_bound_to() {
    let router = emulator();

    let created = call(
        &router,
        "POST",
        &collection_uri("forms"),
        Some(form_data("Patched")),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "the fixture form must be created first, got {} with {:?}",
        created.status, created.body
    );
    let id = created.id();

    let patch = json!({"formActionType": "destroy"});
    let answer = call(
        &router,
        "PATCH",
        &format!("{}/{id}", collection_uri("forms")),
        Some(patch.clone()),
    )
    .await;

    assert_eq!(
        answer.status, 400,
        "a patch outside the modelled shape must be refused with HTTP 400, got {} with {:?}",
        answer.status, answer.body
    );
    let expected: BTreeSet<String> = ["updatedForm.formActionType".to_string()]
        .into_iter()
        .collect();
    let actual = answer.issue_paths("updatedForm");
    assert_eq!(
        actual, expected,
        "the issue must name the member of this operation's payload: expected {expected:?}, got \
         {actual:?}"
    );
    assert_eq!(
        answer.rejected_fields()["updatedForm"]["value"],
        patch,
        "the field must echo the patch as sent, got {:?}",
        answer.rejected_fields()["updatedForm"]["value"]
    );

    // The refused patch changed nothing.
    let read = call(
        &router,
        "GET",
        &format!("{}/{id}", collection_uri("forms")),
        None,
    )
    .await;
    assert_eq!(
        read.body, created.body,
        "a refused patch must store nothing, got {:?} for {:?}",
        read.body, created.body
    );
}

/// Every value each of those enums DOES declare is accepted, so each row above is refused
/// for its value and not for the member it sat at — and an accepted `StartCodegenJob` starts
/// a job the list then reports, while the refused ones left nothing behind.
#[tokio::test]
async fn every_value_the_model_declares_is_accepted_and_nothing_refused_is_stored() {
    let router = emulator();
    let jobs = collection_uri("codegen-jobs");
    let forms = collection_uri("forms");

    // Every row of the refusal table, so none of them stored anything.
    for row in rows() {
        let refused = call(&router, row.method, &row.uri, Some(row.payload)).await;
        assert_eq!(
            refused.status, 400,
            "case {:?}: expected the refusal, got {} with {:?}",
            row.label, refused.status, refused.body
        );
    }

    let mut accepted: Vec<(String, String, Value)> = Vec::new();
    for data_source_type in DATA_SOURCE_TYPES {
        accepted.push((
            format!("a dataSourceType of {data_source_type:?}"),
            jobs.clone(),
            codegen_job_with_schema(data_source_type, "ID"),
        ));
    }
    for data_type in FIELD_DATA_TYPES {
        accepted.push((
            format!("a field dataType of {data_type:?}"),
            jobs.clone(),
            codegen_job_with_schema("DataStore", data_type),
        ));
    }
    for module in JS_MODULES {
        accepted.push((
            format!("a module of {module:?}"),
            jobs.clone(),
            codegen_job_data(json!({"module": module})),
        ));
    }
    for script in JS_SCRIPTS {
        accepted.push((
            format!("a script of {script:?}"),
            jobs.clone(),
            codegen_job_data(json!({"script": script})),
        ));
    }
    for (index, action) in FORM_ACTION_TYPES.iter().enumerate() {
        accepted.push((
            format!("a formActionType of {action:?}"),
            forms.clone(),
            form_data_with(&format!("Action{index}"), "formActionType", json!(action)),
        ));
    }
    for (index, source) in FORM_DATA_SOURCE_TYPES.iter().enumerate() {
        accepted.push((
            format!("a form dataSourceType of {source:?}"),
            forms.clone(),
            form_data_with(
                &format!("Source{index}"),
                "dataType",
                json!({"dataSourceType": source, "dataTypeName": "Post"}),
            ),
        ));
    }
    for (index, decorator) in LABEL_DECORATORS.iter().enumerate() {
        accepted.push((
            format!("a labelDecorator of {decorator:?}"),
            forms.clone(),
            form_data_with(
                &format!("Decorated{index}"),
                "labelDecorator",
                json!(decorator),
            ),
        ));
    }
    for (index, position) in FORM_BUTTON_POSITIONS.iter().enumerate() {
        accepted.push((
            format!("a cta position of {position:?}"),
            forms.clone(),
            form_data_with(
                &format!("Positioned{index}"),
                "cta",
                json!({"position": position}),
            ),
        ));
    }

    let mut started: BTreeSet<String> = BTreeSet::new();
    for (label, uri, payload) in &accepted {
        let answer = call(&router, "POST", uri, Some(payload.clone())).await;
        assert_eq!(
            answer.status, 200,
            "case {label:?}: a value the model declares must be accepted, got {} with {:?}",
            answer.status, answer.body
        );
        assert!(
            answer.body["errors"].is_null(),
            "case {label:?}: an accepted request must carry no rejection envelope, got {:?}",
            answer.body
        );
        if uri == &jobs {
            started.insert(answer.id());
        }
    }

    // Exactly the accepted codegen jobs are listed: the refused requests started none.
    let listed = call(&router, "GET", &jobs, None).await;
    let reported: BTreeSet<String> = listed.body["entities"]
        .as_array()
        .unwrap_or_else(|| panic!("ListCodegenJobs must report a list, got {:?}", listed.body))
        .iter()
        .map(|job| job["id"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(
        reported, started,
        "ListCodegenJobs must report exactly the started jobs: expected {started:?}, got \
         {reported:?}"
    );
}

/// The refusal classes this front end does NOT word: a value outside a `@length` or
/// `@pattern` bound, and an enum bound to the URI rather than to the body. Each keeps the
/// wording this service answers every other invalid input value with — a message naming the
/// member and the requirement, and no `errors` envelope.
#[tokio::test]
async fn another_refusal_class_keeps_the_invalid_parameter_wording() {
    let router = emulator();

    let long_name = "n".repeat(NAME_MAX_LENGTH + 1);
    let rows: Vec<(&str, &str, String, Option<Value>, String)> = vec![
        (
            "a name past the @length max inside the body",
            "POST",
            collection_uri("forms"),
            Some(form_data(&long_name)),
            "formToCreate.name".to_string(),
        ),
        (
            "a required member absent from the body",
            "POST",
            collection_uri("forms"),
            Some(json!({
                "formActionType": "create",
                "dataType": {"dataSourceType": "DataStore", "dataTypeName": "Post"},
                "fields": {},
                "style": {},
                "sectionalElements": {},
                "schemaVersion": "1.0",
            })),
            "formToCreate.name".to_string(),
        ),
        (
            "an appId outside the @pattern its shape declares",
            "POST",
            format!("/app/NotAnAppId/environment/{ENVIRONMENT}/codegen-jobs"),
            Some(codegen_job_data(json!({}))),
            "appId".to_string(),
        ),
        (
            // `provider` targets `TokenProviders`, an enum the URI binds — not the body.
            "an enum the URI binds, outside its value set",
            "POST",
            "/tokens/sketch/refresh".to_string(),
            Some(json!({"token": "figd_token"})),
            "provider".to_string(),
        ),
    ];

    for (label, method, uri, payload, path) in rows {
        let answer = call(&router, method, &uri, payload).await;
        assert_eq!(
            answer.status, 400,
            "case {label:?}: this refusal class is HTTP 400, got {} with {:?}",
            answer.status, answer.body
        );
        assert!(
            answer.body["errors"].is_null(),
            "case {label:?}: this class must carry no rejection envelope, got {:?}",
            answer.body
        );
        let message = answer.message();
        assert!(
            message.contains(&format!("at '{path}'")),
            "case {label:?}: the message must name the member {path:?}, got {message:?}"
        );
        assert!(
            !answer.names_an_error_type(),
            "case {label:?}: the refusal must name no error type, got header {:?} and body {:?}",
            answer.error_type_header,
            answer.body
        );
    }

    // The one declared provider is itself accepted, so the row above is refused for its
    // provider and not for the operation.
    let accepted = call(
        &router,
        "POST",
        &format!("/tokens/{}/refresh", TOKEN_PROVIDERS[0]),
        Some(json!({"token": "figd_token"})),
    )
    .await;
    assert_eq!(
        accepted.status, 200,
        "the one declared provider must be accepted, got {} with {:?}",
        accepted.status, accepted.body
    );
}
