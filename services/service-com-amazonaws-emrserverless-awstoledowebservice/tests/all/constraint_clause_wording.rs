// SPDX-License-Identifier: CC0-1.0

//! What EMR Serverless's `400 ValidationException` says about a member whose value broke a
//! constraint the model declares, end to end over HTTP.
//!
//! THE RULE under test, over the `N validation error(s) detected: …` envelope:
//!
//! * a clause names the member path and the constraint the MODEL declares, and nothing of what
//!   the request carried: no scalar it submitted, no summary of a collection the validating
//!   walk has no scalar rendering for, and not the `null` it writes for a member the request
//!   did not carry at all;
//! * a `@pattern` requirement is quoted as the expression the model declares with the
//!   whole-value anchors (`^` … `$`) it wraps it in removed, so a client that lifts the
//!   expression out of the message and re-applies it works from the text the service
//!   advertises; an expression the model does NOT wrap that way is quoted verbatim;
//! * a constraint broken by one of a COLLECTION's ELEMENTS is stated once at the collection
//!   member, carrying the whole set the element shape declares and no position.
//!
//! The rows span the class the rule generalises over rather than one recorded request: the
//! three bindings a value arrives through (`@httpLabel`, `@httpQuery`, a body member), four
//! constraint classes (`@pattern`, a string's `@length`, a list's `@length`,
//! `@uniqueItems`), several operations and methods, three different `@pattern` expressions —
//! one of them unanchored in the model — and both bounds of the two list members whose
//! maxima differ. Each refusal is also asserted to carry NOTHING of the submitted value, so
//! a row's message cannot vary with the request that produced it.
//!
//! Every expression and bound below is the model's, read with
//! `smithy_query(query="operation",operation="GetJobRun,ListJobRuns,ListApplications,\
//! ListSessions,CancelJobRun,GetSession,CreateApplication,StartJobRun")` and
//! `smithy_query(query="shape",shape="JobRunState,SessionState,JobRunStateSet,\
//! SessionStateSet,ApplicationStateSet,String256")`.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_common::validation_message::hashed_enum_order;
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_emrserverless_awstoledowebservice::EmulatedService;

/// A SigV4 credential scope naming this service's signing name (`emr-serverless`, from
/// `smithy_query(query="service_info")`). It is what routes a request here; request
/// authentication is off, so the signature itself is never checked.
const SIGNED_FOR_EU_WEST_1: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDEXAMPLE/20260101/eu-west-1/emr-serverless/aws4_request, \
     SignedHeaders=host, Signature=abc";

/// The error code every one of these refusals carries: the client-input shape the model
/// declares on each of these operations with `httpError` 400.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// An execution role ARN satisfying `IAMRoleArn`'s pattern, so a `StartJobRun` row is
/// refused for the member it is about and nothing else.
const EXECUTION_ROLE: &str = "arn:aws:iam::000000000000:role/EMRServerlessRole";

/// The expression `ApplicationId`, `JobRunId` and `SessionId` are quoted with: the model's
/// `^[0-9a-z]+$` without the pair it wraps the published expression in.
const ID_EXPRESSION: &str = "[0-9a-z]+";

/// The same for `NextToken` (`^[A-Za-z0-9_=-]+$`).
const TOKEN_EXPRESSION: &str = "[A-Za-z0-9_=-]+";

/// The same for `ApplicationName` (`^[A-Za-z0-9._/#-]+$`).
const APPLICATION_NAME_EXPRESSION: &str = "[A-Za-z0-9._/#-]+";

/// `String256`'s expression, which the model does NOT wrap in the anchor pair (`.*\S.*`):
/// nothing is dropped from it, because an expression carrying no leading `^` and no
/// trailing `$` is not an anchored spelling of another one.
const STRING256_EXPRESSION: &str = r".*\S.*";

/// An application id the model admits, for a path whose refusal is about some OTHER member.
const WELL_FORMED_APPLICATION_ID: &str = "00abcdef0123456789";

/// A job run id the model admits, likewise.
const WELL_FORMED_JOB_RUN_ID: &str = "0000000000000001";

/// One emulator: a router carrying only this service, over one shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What the emulator answered: the HTTP status and the JSON body.
struct Answer {
    status: u16,
    body: Value,
}

impl Answer {
    /// The wire error code (`__type`), or the empty string on a success.
    fn error_code(&self) -> &str {
        let raw = self.body["__type"].as_str().unwrap_or_default();
        raw.rsplit('#').next().unwrap_or_default()
    }

    /// The `message` member of an error body, or the empty string when there is none.
    fn message(&self) -> &str {
        self.body["message"].as_str().unwrap_or_default()
    }

    /// The value at a JSON pointer, or `Value::Null`.
    fn at(&self, pointer: &str) -> Value {
        self.body.pointer(pointer).cloned().unwrap_or(Value::Null)
    }
}

async fn call(router: &MultiServiceRouter, method: &str, uri: &str, body: Option<Value>) -> Answer {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "emr-serverless.eu-west-1.amazonaws.com")
        .header("authorization", SIGNED_FOR_EU_WEST_1);
    if !payload.is_empty() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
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
    Answer { status, body }
}

/// Create an application and return its id. Nothing here waits on its lifecycle: every row
/// below is decided at the request boundary, before any handler reads a state.
async fn application(router: &MultiServiceRouter, token: &str) -> String {
    let created = call(
        router,
        "POST",
        "/applications",
        Some(json!({ "clientToken": token, "releaseLabel": "emr-7.1.0", "type": "SPARK" })),
    )
    .await;
    assert_eq!(
        created.status, 200,
        "case {token:?}: CreateApplication expected 200, got {} with {:?}",
        created.status, created.body
    );
    created
        .at("/applicationId")
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// A `?states=` query naming each of `states` once per entry, as a repeated query
/// parameter — how a `@httpQuery` list travels.
fn states_query(states: &[&str]) -> String {
    let named: Vec<String> = states.iter().map(|state| format!("states={state}")).collect();
    format!("?{}", named.join("&"))
}

/// The clause this service states for one broken constraint: the member path and the
/// requirement, with no value half at all.
fn clause(member_path: &str, requirement: &str) -> String {
    format!("Value at '{member_path}' failed to satisfy constraint: {requirement}")
}

/// One refused request, and what its refusal must say.
struct RefusedCase {
    /// How a failed assertion names the row.
    case: String,
    method: &'static str,
    uri: String,
    body: Option<Value>,
    /// One clause per constraint the request broke, in the order the walk reports them.
    clauses: Vec<String>,
    /// Text of the request — or the model's anchored form of a pattern — that the message
    /// must not carry.
    withheld: Vec<String>,
}

/// Drive `row` and assert the refusal states exactly its clauses, under the envelope for
/// however many there are, and nothing of what the request carried.
async fn refuses(router: &MultiServiceRouter, row: RefusedCase) {
    let answer = call(router, row.method, &row.uri, row.body).await;
    let case = &row.case;
    assert_eq!(
        answer.status, 400,
        "case {case:?}: expected 400, got {} with {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        VALIDATION_EXCEPTION,
        "case {case:?}: expected {VALIDATION_EXCEPTION}, got {:?}",
        answer.body
    );
    let expected = if row.clauses.len() == 1 {
        format!("1 validation error detected: {}", row.clauses[0])
    } else {
        format!(
            "{} validation errors detected: {}",
            row.clauses.len(),
            row.clauses.join("; ")
        )
    };
    assert_eq!(
        answer.message(),
        expected,
        "case {case:?}: expected the member path and the modelled constraint alone, got {:?}",
        answer.message()
    );
    states_no_value(case, &answer, &row.withheld);
}

/// Assert `answer`'s message carries no rendering of the value the request submitted: no
/// quoted value half at all, and none of the `withheld` fragments a request-shaped message
/// would have spliced in.
fn states_no_value(case: &str, answer: &Answer, withheld: &[String]) {
    assert!(
        !answer.message().contains("Value '"),
        "case {case:?}: a clause must quote no value, got {:?}",
        answer.message()
    );
    for fragment in withheld {
        assert!(
            !answer.message().contains(fragment.as_str()),
            "case {case:?}: {fragment:?} is the request's own and must not appear, got {:?}",
            answer.message()
        );
    }
}

/// The clause a `@pattern` violation of `member_path` states: the member, the `expression`
/// the service advertises, and no value.
fn pattern_clause(member_path: &str, expression: &str) -> String {
    clause(
        member_path,
        &format!("Member must satisfy regular expression pattern: {expression}"),
    )
}

/// `declared` — an enumerated type's values as the model declares them — as a clause lists
/// them: the order the admissible values' own table is walked in, which is the fleet's one
/// derivation of it (`service_common::validation_message::hashed_enum_order`), bracketed.
fn listed(declared: &[&str]) -> String {
    format!("[{}]", hashed_enum_order(declared).join(", "))
}

/// The clause a constraint broken by one of `collection`'s ELEMENTS states: the collection
/// member, the element shape's whole declared `set` nested inside the one wrapper for it,
/// and no value.
fn element_set_clause(collection: &str, set: &str) -> String {
    clause(
        collection,
        &format!("Member must satisfy constraint: [Member must satisfy enum value set: {set}]"),
    )
}

/// The fragments a `@pattern` refusal must NOT carry: the value the request submitted, and
/// the anchored form the model wraps the published expression in.
fn withheld_by_a_pattern_clause(submitted: &str, expression: &str) -> Vec<String> {
    vec![submitted.to_string(), format!("pattern: ^{expression}$")]
}

/// A `@pattern` clause names the member and the model's expression without the whole-value
/// anchors, and never the value that missed it.
///
/// The rows differ along the binding the value arrived through (`@httpLabel` on three
/// operations and two methods, `@httpQuery`, a body member), the member, the expression and
/// the shape of the offending value — the rule generalises over all of them.
#[tokio::test]
async fn a_pattern_clause_states_the_unanchored_expression_and_no_value() {
    let router = emulator();

    let rows = vec![
        RefusedCase {
            case: "GetJobRun(jobRunId with uppercase)".to_string(),
            method: "GET",
            uri: format!("/applications/{WELL_FORMED_APPLICATION_ID}/jobruns/00GGGGGGGGGGG000"),
            body: None,
            clauses: vec![pattern_clause("jobRunId", ID_EXPRESSION)],
            withheld: withheld_by_a_pattern_clause("00GGGGGGGGGGG000", ID_EXPRESSION),
        },
        RefusedCase {
            case: "GetJobRun(applicationId with uppercase)".to_string(),
            method: "GET",
            uri: format!("/applications/APP-1/jobruns/{WELL_FORMED_JOB_RUN_ID}"),
            body: None,
            clauses: vec![pattern_clause("applicationId", ID_EXPRESSION)],
            withheld: withheld_by_a_pattern_clause("APP-1", ID_EXPRESSION),
        },
        RefusedCase {
            case: "CancelJobRun(jobRunId with a hyphen)".to_string(),
            method: "DELETE",
            uri: format!("/applications/{WELL_FORMED_APPLICATION_ID}/jobruns/run-7"),
            body: None,
            clauses: vec![pattern_clause("jobRunId", ID_EXPRESSION)],
            withheld: withheld_by_a_pattern_clause("run-7", ID_EXPRESSION),
        },
        RefusedCase {
            case: "GetSession(sessionId with an underscore)".to_string(),
            method: "GET",
            uri: format!("/applications/{WELL_FORMED_APPLICATION_ID}/sessions/session_9"),
            body: None,
            clauses: vec![pattern_clause("sessionId", ID_EXPRESSION)],
            withheld: withheld_by_a_pattern_clause("session_9", ID_EXPRESSION),
        },
        RefusedCase {
            case: "ListJobRuns(nextToken with a space)".to_string(),
            method: "GET",
            uri: format!(
                "/applications/{WELL_FORMED_APPLICATION_ID}/jobruns?nextToken=not%20a%20token%21"
            ),
            body: None,
            clauses: vec![pattern_clause("nextToken", TOKEN_EXPRESSION)],
            withheld: withheld_by_a_pattern_clause("not a token!", TOKEN_EXPRESSION),
        },
        RefusedCase {
            case: "CreateApplication(name with a space)".to_string(),
            method: "POST",
            uri: "/applications".to_string(),
            body: Some(json!({
                "clientToken": "tok-pattern-name",
                "releaseLabel": "emr-7.1.0",
                "type": "SPARK",
                "name": "spark app",
            })),
            clauses: vec![pattern_clause("name", APPLICATION_NAME_EXPRESSION)],
            withheld: withheld_by_a_pattern_clause("spark app", APPLICATION_NAME_EXPRESSION),
        },
        RefusedCase {
            // `String256`'s expression carries no anchor pair, so it is quoted exactly as
            // the model writes it — `$` and all. Nothing of the expression is withheld
            // here: the clause asserted is the whole requirement either way.
            case: "StartJobRun(name of whitespace only)".to_string(),
            method: "POST",
            uri: format!("/applications/{WELL_FORMED_APPLICATION_ID}/jobruns"),
            body: Some(json!({
                "clientToken": "tok-pattern-run-name",
                "executionRoleArn": EXECUTION_ROLE,
                "jobDriver": { "sparkSubmit": { "entryPoint": "s3://bucket/app.py" } },
                "name": "   ",
            })),
            clauses: vec![pattern_clause("name", STRING256_EXPRESSION)],
            withheld: vec![],
        },
    ];

    for row in rows {
        refuses(&router, row).await;
    }
}

/// A `@length` clause names the member and the modelled bound, and never the value or its
/// size — for a string, and for a LIST, whose size the validating walk renders as `<n>
/// items` for want of a scalar form.
///
/// The rows differ along the measured type (string, list), the bound broken (a maximum of
/// 64 on `ApplicationId`/`JobRunId`/`ClientToken`, of 8 on `JobRunStateSet`, of 7 on
/// `ApplicationStateSet`) and the binding (`@httpLabel`, `@httpQuery`, a body member).
#[tokio::test]
async fn a_length_clause_states_the_modelled_bound_and_no_value() {
    let router = emulator();
    let sixty_five_lowercase = "a".repeat(65);
    let sixty_five_token_chars = "t".repeat(65);
    // The nine `JobRunState` values, which is one past `JobRunStateSet`'s maximum of 8 and
    // the only filter that breaks it without also repeating an entry.
    let nine_job_run_states = [
        "SUBMITTED",
        "PENDING",
        "SCHEDULED",
        "RUNNING",
        "SUCCESS",
        "FAILED",
        "CANCELLING",
        "CANCELLED",
        "QUEUED",
    ];

    let rows = vec![
        RefusedCase {
            case: "GetJobRun(jobRunId of 65 characters)".to_string(),
            method: "GET",
            uri: format!(
                "/applications/{WELL_FORMED_APPLICATION_ID}/jobruns/{sixty_five_lowercase}"
            ),
            body: None,
            clauses: vec![clause(
                "jobRunId",
                "Member must have length less than or equal to 64",
            )],
            withheld: vec![sixty_five_lowercase.clone()],
        },
        RefusedCase {
            case: "GetSession(applicationId of 65 characters)".to_string(),
            method: "GET",
            uri: format!("/applications/{sixty_five_lowercase}/sessions/{WELL_FORMED_JOB_RUN_ID}"),
            body: None,
            clauses: vec![clause(
                "applicationId",
                "Member must have length less than or equal to 64",
            )],
            withheld: vec![sixty_five_lowercase.clone()],
        },
        RefusedCase {
            case: "CreateApplication(clientToken of 65 characters)".to_string(),
            method: "POST",
            uri: "/applications".to_string(),
            body: Some(json!({
                "clientToken": sixty_five_token_chars,
                "releaseLabel": "emr-7.1.0",
                "type": "SPARK",
            })),
            clauses: vec![clause(
                "clientToken",
                "Member must have length less than or equal to 64",
            )],
            withheld: vec![sixty_five_token_chars.clone()],
        },
        RefusedCase {
            case: "ListJobRuns(states of 9 entries)".to_string(),
            method: "GET",
            uri: format!(
                "/applications/{WELL_FORMED_APPLICATION_ID}/jobruns{}",
                states_query(&nine_job_run_states)
            ),
            body: None,
            clauses: vec![clause(
                "states",
                "Member must have length less than or equal to 8",
            )],
            // Neither the filter's size nor the walk's own `<n> items` rendering of it.
            withheld: vec!["9 items".to_string(), "items".to_string()],
        },
    ];

    for row in rows {
        refuses(&router, row).await;
    }
}

/// The two OTHER list members' maxima are the model's own, and a filter that breaks the
/// maximum AND `@uniqueItems` states both clauses with no value either.
///
/// `SessionStateSet` admits 8 entries and `SessionState` declares exactly 8 values, and
/// `ApplicationStateSet` admits 7 of `ApplicationState`'s 7 — so one past either maximum
/// necessarily repeats an entry, and the refusal carries the length clause beside the
/// uniqueness one.
#[tokio::test]
async fn a_list_over_its_maximum_states_the_models_bound_whatever_else_it_broke() {
    let router = emulator();

    // (case, uri, the member, the bound the model declares, the size the request sent)
    let rows: Vec<(&str, String, &str, u32, &str)> = vec![
        (
            "ListSessions(states of 9 entries, one repeated)",
            format!(
                "/applications/{WELL_FORMED_APPLICATION_ID}/sessions{}",
                states_query(&[
                    "SUBMITTED",
                    "STARTING",
                    "STARTED",
                    "IDLE",
                    "BUSY",
                    "FAILED",
                    "TERMINATING",
                    "TERMINATED",
                    "IDLE",
                ])
            ),
            "states",
            8,
            "9 items",
        ),
        (
            "ListApplications(states of 8 entries, one repeated)",
            format!(
                "/applications{}",
                states_query(&[
                    "CREATING",
                    "CREATED",
                    "STARTING",
                    "STARTED",
                    "STOPPING",
                    "STOPPED",
                    "TERMINATED",
                    "CREATED",
                ])
            ),
            "states",
            7,
            "8 items",
        ),
    ];

    for (case, uri, member, bound, sent) in rows {
        let answer = call(&router, "GET", &uri, None).await;
        assert_eq!(
            answer.status, 400,
            "case {case:?}: expected 400, got {} with {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.error_code(),
            VALIDATION_EXCEPTION,
            "case {case:?}: expected {VALIDATION_EXCEPTION}, got {:?}",
            answer.body
        );
        let expected = clause(
            member,
            &format!("Member must have length less than or equal to {bound}"),
        );
        assert!(
            answer.message().contains(&expected),
            "case {case:?}: expected the clause {expected:?}, got {:?}",
            answer.message()
        );
        assert!(
            answer.message().contains("validation error"),
            "case {case:?}: expected the validation-error envelope, got {:?}",
            answer.message()
        );
        states_no_value(
            case,
            &answer,
            &[sent.to_string(), "items".to_string()],
        );
    }
}

/// A constraint one of a COLLECTION's ELEMENTS broke is stated ONCE at the collection
/// member, carrying the whole set the element shape declares — no position, no `member`
/// step, and nothing of the offending element.
///
/// The three rows are the three `states` filters this model declares, each over a different
/// enumerated type (`smithy_query(query="shape",shape="JobRunStateSet,SessionStateSet,\
/// ApplicationStateSet")`). The first states the set literally, in the order the layer in
/// front of this service walks its own table of the admissible values; the other two build
/// that order with the fleet's one derivation of it, over the values the model declares.
#[tokio::test]
async fn an_offending_element_is_stated_at_the_collection_member() {
    let router = emulator();

    // `JobRunState`'s nine values as this service lists them: ascending bucket of each
    // value's own string hash, which for this set is a total order (no two share a bucket).
    let job_run_states = "[SUCCESS, SCHEDULED, CANCELLING, CANCELLED, QUEUED, PENDING, \
                           SUBMITTED, FAILED, RUNNING]";
    // `SessionState`'s and `ApplicationState`'s values as the model declares them
    // (`smithy_query(query="shape",shape="SessionState,ApplicationState")`), listed in the
    // same order by the shared derivation of it.
    let session_states = listed(&[
        "SUBMITTED",
        "STARTING",
        "STARTED",
        "IDLE",
        "BUSY",
        "FAILED",
        "TERMINATING",
        "TERMINATED",
    ]);
    let application_states = listed(&[
        "CREATING",
        "CREATED",
        "STARTING",
        "STARTED",
        "STOPPING",
        "STOPPED",
        "TERMINATED",
    ]);

    let rows = vec![
        RefusedCase {
            case: "ListJobRuns(states=NOPE)".to_string(),
            method: "GET",
            uri: format!("/applications/{WELL_FORMED_APPLICATION_ID}/jobruns?states=NOPE"),
            body: None,
            clauses: vec![element_set_clause("states", job_run_states)],
            withheld: vec!["NOPE".to_string(), "states.1".to_string()],
        },
        RefusedCase {
            case: "ListSessions(states=NOPE)".to_string(),
            method: "GET",
            uri: format!("/applications/{WELL_FORMED_APPLICATION_ID}/sessions?states=NOPE"),
            body: None,
            clauses: vec![element_set_clause("states", &session_states)],
            withheld: vec!["NOPE".to_string(), "states.1".to_string()],
        },
        RefusedCase {
            case: "ListApplications(states=NOPE)".to_string(),
            method: "GET",
            uri: "/applications?states=NOPE".to_string(),
            body: None,
            clauses: vec![element_set_clause("states", &application_states)],
            withheld: vec!["NOPE".to_string(), "states.1".to_string()],
        },
    ];

    for row in rows {
        refuses(&router, row).await;
    }
}

/// A request that broke SEVERAL constraints states one clause per constraint, each the
/// member path and the requirement alone, under the plural envelope.
///
/// Two rows: two members of one operation, and two constraints of ONE member — the member
/// path repeats in the second, which is what distinguishes the clauses from one another.
#[tokio::test]
async fn several_clauses_each_state_the_member_and_the_constraint_alone() {
    let router = emulator();

    let rows = vec![
        RefusedCase {
            case: "GetJobRun(both labels with uppercase)".to_string(),
            method: "GET",
            uri: "/applications/APP/jobruns/RUN".to_string(),
            body: None,
            clauses: vec![
                pattern_clause("applicationId", ID_EXPRESSION),
                pattern_clause("jobRunId", ID_EXPRESSION),
            ],
            withheld: vec!["APP".to_string(), "RUN".to_string()],
        },
        RefusedCase {
            case: "CreateApplication(name empty)".to_string(),
            method: "POST",
            uri: "/applications".to_string(),
            body: Some(json!({
                "clientToken": "tok-two-clauses",
                "releaseLabel": "emr-7.1.0",
                "type": "SPARK",
                "name": "",
            })),
            clauses: vec![
                clause("name", "Member must have length greater than or equal to 1"),
                pattern_clause("name", APPLICATION_NAME_EXPRESSION),
            ],
            withheld: vec![],
        },
    ];

    for row in rows {
        refuses(&router, row).await;
    }
}

/// A member the request did not carry is stated the same way: the member path and the
/// requirement, with no value half — not even the `null` the framework writes where a
/// submitted value would go.
#[tokio::test]
async fn an_absent_required_member_states_no_value_either() {
    let router = emulator();
    let answer = call(
        &router,
        "POST",
        "/applications",
        Some(json!({ "clientToken": "tok-absent", "type": "SPARK" })),
    )
    .await;
    assert_eq!(
        answer.status, 400,
        "case CreateApplication(no releaseLabel): expected 400, got {} with {:?}",
        answer.status, answer.body
    );
    assert_eq!(
        answer.error_code(),
        VALIDATION_EXCEPTION,
        "case CreateApplication(no releaseLabel): expected {VALIDATION_EXCEPTION}, got {:?}",
        answer.body
    );
    assert_eq!(
        answer.message(),
        format!(
            "1 validation error detected: {}",
            clause("releaseLabel", "Member must not be null")
        ),
        "case CreateApplication(no releaseLabel): expected the member and the requirement \
         alone, got {:?}",
        answer.message()
    );
}

/// Each value the model DOES admit is still served: a refusal that quotes no value would be
/// just as wrong if it refused what the model allows.
///
/// The rows sit on each published bound — a list filled to its maximum, an id of the
/// maximum length, a name the expression admits — and on the `@pattern`s themselves.
#[tokio::test]
async fn the_values_the_model_admits_are_still_served() {
    let router = emulator();
    let application_id = application(&router, "tok-admitted").await;
    let sixty_four_lowercase = "b".repeat(64);

    // A filter of exactly the maximum number of entries is admitted on both list members.
    let eight_job_run_states = states_query(&[
        "SUBMITTED",
        "PENDING",
        "SCHEDULED",
        "RUNNING",
        "SUCCESS",
        "FAILED",
        "CANCELLING",
        "CANCELLED",
    ]);
    let seven_application_states = states_query(&[
        "CREATING",
        "CREATED",
        "STARTING",
        "STARTED",
        "STOPPING",
        "STOPPED",
        "TERMINATED",
    ]);

    // (case, method, uri, body, the status the emulator must answer)
    let admitted: Vec<(&str, &str, String, Option<Value>, u16)> = vec![
        (
            "ListJobRuns(states filled to the maximum of 8)",
            "GET",
            format!("/applications/{application_id}/jobruns{eight_job_run_states}"),
            None,
            200,
        ),
        (
            "ListApplications(states filled to the maximum of 7)",
            "GET",
            format!("/applications{seven_application_states}"),
            None,
            200,
        ),
        (
            "GetJobRun(a well-formed id of the maximum length)",
            "GET",
            format!("/applications/{application_id}/jobruns/{sixty_four_lowercase}"),
            None,
            404,
        ),
        (
            "CreateApplication(a name the expression admits)",
            "POST",
            "/applications".to_string(),
            Some(json!({
                "clientToken": "tok-admitted-name",
                "releaseLabel": "emr-7.1.0",
                "type": "SPARK",
                "name": "My.App_1/#2-3",
            })),
            200,
        ),
    ];

    for (case, method, uri, body, status) in admitted {
        let answer = call(&router, method, &uri, body).await;
        assert_eq!(
            answer.status, status,
            "case {case:?}: expected {status}, got {} with {:?}",
            answer.status, answer.body
        );
        assert!(
            !answer.message().contains("failed to satisfy constraint"),
            "case {case:?}: the model admits this value, got {:?}",
            answer.message()
        );
    }

    // A `StartJobRun$name` carrying a non-whitespace character satisfies `String256`'s
    // expression, so whatever the application's lifecycle then says about the submit, it is
    // not a constraint refusal.
    let submitted = call(
        &router,
        "POST",
        &format!("/applications/{application_id}/jobruns"),
        Some(json!({
            "clientToken": "tok-admitted-run",
            "executionRoleArn": EXECUTION_ROLE,
            "jobDriver": { "sparkSubmit": { "entryPoint": "s3://bucket/app.py" } },
            "name": " nightly load ",
        })),
    )
    .await;
    assert!(
        !submitted.message().contains("failed to satisfy constraint"),
        "case StartJobRun(a name the expression admits): expected no constraint refusal, got \
         {} with {:?}",
        submitted.status,
        submitted.body
    );
}
