// SPDX-License-Identifier: CC0-1.0

//! How an inference call against a training session is ADMITTED, and what it is answered
//! with, end to end over the wire.
//!
//! RULE: a training session is served inference by the model the control plane's record of
//! it names — a checkpoint written on the session when it has one, else the base model it
//! adapts — so what decides whether the call is served at all is the session's LIFECYCLE
//! alone: a name no `CreateTrainingSession` minted is `404 ResourceNotFoundException`, a
//! session outside the states that accept requests is `409 ConflictException` stating that
//! state, and nothing about what the session has WRITTEN is a precondition of being
//! sampled. The body a served call carries is then the MODEL's to judge — the service
//! "passes the request body to the model without modification" — so a chat completion
//! request that names no `model` is refused `400 ValidationException` with `model is
//! required`, and one that does name a model is answered the completion that protocol
//! defines: the chunks `SampleResponseStream` documents (`data: {JSON}` events of
//! `chat.completion.chunk`, terminated by `data: [DONE]`) on the streaming surface and the
//! single `chat.completion` object they add up to on the synchronous one, each accounting
//! the tokens it really served.
//!
//! The rows span what the rule generalises over rather than one recorded call: both
//! inference surfaces; what the session holds (no checkpoint, one, several); every
//! lifecycle state the control plane reports a session in; every form of body no `model`
//! can be read from (absent, empty, not JSON, not an object, the member empty, the member
//! not a string, the member missing beside other members); and the token ceiling the body
//! sets, at its lowest value and far above what is generated.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_sagemakertrainingsessionruntime_legorouterservice::state;
use service_com_amazonaws_sagemakertrainingsessionruntime_legorouterservice::EmulatedService;

/// The account id every generated emulator presents.
const ACCOUNT: &str = engine::EMULATOR_ACCOUNT_ID;

/// The Region every call here signs for.
const REGION: &str = "us-west-2";

/// The base model every session here is created against: the model its inference calls are
/// served by until a checkpoint of its own has been written.
fn base_model_arn() -> String {
    format!(
        "arn:aws:sagemaker:{REGION}:aws:hub-content/SageMakerPublicHub/Model/\
         meta-textgeneration-llama-3-8b/1.0.0"
    )
}

/// How many polls a terminal status is waited for, and how long each one waits. Far above
/// the service's own execution span, so a loaded host still passes.
const POLL_BUDGET: u32 = 400;
/// See [`POLL_BUDGET`].
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One emulator: a shared engine with this service mounted on the production router.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // The cases assert behaviour, not signatures; the emulator verifies signatures
        // itself and a service never checks them.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        Self { router, engine }
    }

    /// Register `name` in a settled `status`, the way the SageMaker control plane's
    /// `CreateTrainingSession` and `StopTrainingSession` publish it: the only thing that
    /// makes a training session exist, since this runtime API models no create.
    fn create_session(&self, name: &str, status: &str) {
        self.engine
            .state::<service_common::training_sessions::TrainingSessionDirectory>()
            .lock()
            .register(service_common::training_sessions::TrainingSessionRecord {
                name: name.to_string(),
                arn: engine::emulator_arn("sagemaker", REGION, &format!("training-session/{name}")),
                lifecycle: service_common::training_sessions::TrainingSessionLifecycle::settled(
                    status,
                ),
                base_model_arn: base_model_arn(),
            });
    }
}

/// What the emulator answered.
struct Answer {
    status: u16,
    error_type: Option<String>,
    content_type: Option<String>,
    body: Vec<u8>,
}

impl Answer {
    fn json(&self) -> Value {
        if self.body.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    /// The wire error code a client branches on: the `x-amzn-errortype` header the
    /// restJson1 envelope carries, falling back to the body's `__type`.
    fn error_code(&self) -> String {
        let raw = self.error_type.clone().unwrap_or_else(|| {
            self.json()
                .get("__type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        });
        raw.rsplit('#')
            .next()
            .unwrap_or_default()
            .split(':')
            .next()
            .unwrap_or_default()
            .to_string()
    }

    fn message(&self) -> String {
        self.json()
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Send one request whose SigV4 credential scope names [`REGION`].
async fn call(
    emulator: &Emulator,
    method: &str,
    path: &str,
    body: &[u8],
    headers: &[(&str, String)],
) -> Answer {
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/sagemaker/aws4_request, \
         SignedHeaders=host, Signature=00"
    );
    let mut request = http::Request::builder()
        .method(method)
        .uri(format!(
            "https://training-session-runtime.sagemaker.{REGION}.amazonaws.com{path}"
        ))
        .header("authorization", authorization)
        .header("content-type", "application/json");
    for (name, value) in headers {
        request = request.header(*name, value.as_str());
    }
    let response = emulator
        .router
        .dispatch(
            request
                .body(bytes::Bytes::copy_from_slice(body))
                .expect("the test request builds"),
        )
        .await;
    Answer {
        status: response.status().as_u16(),
        error_type: response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string),
        content_type: response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .map(str::to_string),
        body: response.body().to_vec(),
    }
}

/// One inference surface of this service: both take the same input and resolve the same
/// way, so every rule below is driven over both.
#[derive(Clone, Copy)]
struct Surface {
    case: &'static str,
    /// `{}` stands for the session name in the path.
    path: &'static str,
}

const SURFACES: [Surface; 2] = [
    Surface {
        case: "SampleTrainingSession",
        path: "/training-sessions/{}/sample",
    },
    Surface {
        case: "SampleTrainingSessionWithResponseStream",
        path: "/training-sessions/{}/sample-with-response-stream",
    },
];

/// Call `surface` against `session` with `body` and the headers given.
async fn infer(
    emulator: &Emulator,
    surface: Surface,
    session: &str,
    body: &[u8],
    headers: &[(&str, String)],
) -> Answer {
    call(
        emulator,
        "POST",
        &surface.path.replace("{}", session),
        body,
        headers,
    )
    .await
}

/// A chat completion request body naming `model`, under the token ceiling `max_tokens`.
fn completion_request(model: &str, max_tokens: i64) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "model": model,
        "messages": [{"role": "user", "content": "Name one primary color."}],
        "max_tokens": max_tokens,
        "stream": true,
    }))
    .expect("the body serializes")
}

/// The `data:` payloads of a Server-Sent Events body, in the order they arrive.
///
/// `SampleResponseStream`: "Each event is a `data: {JSON}` line containing a chat
/// completion chunk, and the stream is terminated by `data: [DONE]`."
fn sse_events(body: &[u8], case: &str) -> Vec<String> {
    String::from_utf8_lossy(body)
        .split("\n\n")
        .map(str::trim_end)
        .filter(|frame| !frame.is_empty())
        .map(|frame| {
            frame
                .strip_prefix("data: ")
                .unwrap_or_else(|| {
                    panic!("case {case:?}: every event of a stream is a `data: ` line, got {frame:?}")
                })
                .to_string()
        })
        .collect()
}

/// The chat completion a served call carries, read off whichever surface answered it: the
/// single object the synchronous surface answers, and the object the streamed chunks add up
/// to on the other.
struct Served {
    /// The model that served the request.
    model: String,
    /// The text the completion carries.
    content: String,
    finish_reason: String,
    prompt_tokens: i64,
    completion_tokens: i64,
    total_tokens: i64,
}

/// Read the completion `answer` carries for `surface`, failing the case when it is not the
/// shape that surface answers.
fn served(surface: Surface, answer: &Answer, case: &str) -> Served {
    if surface.path.ends_with("sample") {
        let body = answer.json();
        assert_eq!(
            body["object"].as_str(),
            Some("chat.completion"),
            "case {case:?}: expected a chat completion object, got {}",
            answer.text()
        );
        return Served {
            model: body["model"].as_str().unwrap_or_default().to_string(),
            content: body["choices"][0]["message"]["content"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            finish_reason: body["choices"][0]["finish_reason"]
                .as_str()
                .unwrap_or_default()
                .to_string(),
            prompt_tokens: body["usage"]["prompt_tokens"].as_i64().unwrap_or(-1),
            completion_tokens: body["usage"]["completion_tokens"].as_i64().unwrap_or(-1),
            total_tokens: body["usage"]["total_tokens"].as_i64().unwrap_or(-1),
        };
    }

    let events = sse_events(&answer.body, case);
    assert_eq!(
        events.last().map(String::as_str),
        Some("[DONE]"),
        "case {case:?}: the stream must end with the [DONE] marker, got {events:?}"
    );
    let mut streamed = Served {
        model: String::new(),
        content: String::new(),
        finish_reason: String::new(),
        prompt_tokens: -1,
        completion_tokens: -1,
        total_tokens: -1,
    };
    let mut id = String::new();
    for (index, event) in events.iter().take(events.len() - 1).enumerate() {
        let chunk: Value = serde_json::from_str(event)
            .unwrap_or_else(|e| panic!("case {case:?}: event {index} is not JSON ({e}): {event:?}"));
        assert_eq!(
            chunk["object"].as_str(),
            Some("chat.completion.chunk"),
            "case {case:?}: event {index} must be a chat completion chunk, got {chunk}"
        );
        let chunk_id = chunk["id"].as_str().unwrap_or_default().to_string();
        if id.is_empty() {
            id = chunk_id.clone();
        }
        assert_eq!(
            chunk_id, id,
            "case {case:?}: every chunk of one stream carries one id, got {chunk}"
        );
        streamed.model = chunk["model"].as_str().unwrap_or_default().to_string();
        if let Some(piece) = chunk["choices"][0]["delta"]["content"].as_str() {
            streamed.content.push_str(piece);
        }
        if let Some(reason) = chunk["choices"][0]["finish_reason"].as_str() {
            streamed.finish_reason = reason.to_string();
        }
        if let Some(served) = chunk["usage"]["completion_tokens"].as_i64() {
            streamed.completion_tokens = served;
            streamed.prompt_tokens = chunk["usage"]["prompt_tokens"].as_i64().unwrap_or(-1);
            streamed.total_tokens = chunk["usage"]["total_tokens"].as_i64().unwrap_or(-1);
        }
    }
    streamed
}

/// Write one checkpoint on `session` through a training operation and answer the model
/// package ARN it published, which is what makes a checkpoint of a session real.
async fn write_checkpoint(emulator: &Emulator, session: &str, sequence: i64) -> String {
    let submit = call(
        emulator,
        "POST",
        &format!("/v1/training-sessions/{session}/operations"),
        &serde_json::to_vec(&json!({
            "sequenceNumber": sequence,
            "operationConfig": {"saveState": {"description": "a resumable checkpoint"}},
        }))
        .expect("the body serializes"),
        &[],
    )
    .await;
    assert_eq!(
        submit.status,
        200,
        "case seq {sequence}: the checkpoint submit must be accepted, got {} {}",
        submit.status,
        submit.text()
    );
    let id = submit.json()["operationId"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    // Poll for the CONDITION the write is waiting on — a terminal status — rather than for
    // a fixed time.
    for _ in 0..POLL_BUDGET {
        let poll = call(
            emulator,
            "GET",
            &format!("/v1/training-sessions/{session}/operations/{id}"),
            &[],
            &[],
        )
        .await;
        let arn = poll.json()["operationResult"]["saveState"]["modelPackageArn"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        if !arn.is_empty() {
            return arn;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("case seq {sequence}: the checkpoint operation never published a model package");
}

/// RULE: a session in an accepting state is served inference by the model its record names,
/// whatever it has written: the checkpoint it currently resolves to when one has been
/// written, and the base model the control plane recorded for it when none has.
#[tokio::test]
async fn inference_is_served_by_the_model_the_session_resolves_to() {
    let emulator = Emulator::new();

    for surface in SURFACES {
        let session = format!(
            "holdings-{}",
            if surface.path.ends_with("sample") {
                "sync"
            } else {
                "stream"
            }
        );
        emulator.create_session(&session, "Running");

        // No checkpoint has been written yet: the base model serves the request.
        let case = format!("{}: a session that has written no checkpoint", surface.case);
        let answer = infer(
            &emulator,
            surface,
            &session,
            &completion_request("openai/gpt-oss-20b", 12),
            &[],
        )
        .await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: expected the call to be served, got {} {}",
            answer.status,
            answer.text()
        );
        let completion = served(surface, &answer, &case);
        assert_eq!(
            completion.model,
            base_model_arn(),
            "case {case:?}: expected the session's base model to have served it, got {:?}",
            completion.model
        );

        // Then one checkpoint, then a second: the newest checkpoint of the session is what
        // serves the request from then on, and it is readable back through the inference
        // call that uses it.
        for sequence in 1..=2 {
            let checkpoint = write_checkpoint(&emulator, &session, sequence).await;
            let case = format!("{}: a session holding {sequence} checkpoint(s)", surface.case);
            let answer = infer(
                &emulator,
                surface,
                &session,
                &completion_request("openai/gpt-oss-20b", 12),
                &[],
            )
            .await;
            assert_eq!(
                answer.status,
                200,
                "case {case:?}: expected the call to be served, got {} {}",
                answer.status,
                answer.text()
            );
            let completion = served(surface, &answer, &case);
            assert_eq!(
                completion.model, checkpoint,
                "case {case:?}: expected the checkpoint just written to serve it, got {:?}",
                completion.model
            );

            // And the caller can name that checkpoint explicitly, while a well-formed ARN
            // the session never wrote is not a model of this session at all.
            let named = infer(
                &emulator,
                surface,
                &session,
                &completion_request("openai/gpt-oss-20b", 12),
                &[("x-amzn-sagemaker-model-package", checkpoint.clone())],
            )
            .await;
            assert_eq!(
                named.status,
                200,
                "case {case:?}: naming a checkpoint the session holds must be served, got \
                 {} {}",
                named.status,
                named.text()
            );
            let elsewhere = format!("arn:aws:sagemaker:{REGION}:{ACCOUNT}:model-package/elsewhere/1");
            let unknown = infer(
                &emulator,
                surface,
                &session,
                &completion_request("openai/gpt-oss-20b", 12),
                &[("x-amzn-sagemaker-model-package", elsewhere.clone())],
            )
            .await;
            assert_eq!(
                (unknown.status, unknown.error_code(), unknown.message()),
                (
                    404,
                    "ResourceNotFoundException".to_string(),
                    state::checkpoint_not_of_session(&elsewhere, &session)
                ),
                "case {case:?}: a model package the session never wrote is not found, got \
                 {} {}",
                unknown.status,
                unknown.text()
            );
        }
    }
}

/// RULE: the only thing that CONFLICTS with an inference call is the session's lifecycle
/// state — a session outside the states that accept requests is refused 409 stating that
/// state, one the control plane never created is 404, and a session in either accepting
/// state is served.
#[tokio::test]
async fn only_the_lifecycle_state_refuses_a_live_session() {
    let emulator = Emulator::new();

    // Every `TrainingSessionStatus` the control plane reports a session in: "The session
    // must be in Running or Blocked state to accept requests" — `ConflictException`.
    let states = [
        ("Running", true),
        ("Blocked", true),
        ("Created", false),
        ("Scheduled", false),
        ("Stopping", false),
        ("Stopped", false),
        ("Failed", false),
        ("Expired", false),
        ("Deleting", false),
    ];

    for (status, accepts) in states {
        let session = format!("lifecycle-{}", status.to_lowercase());
        emulator.create_session(&session, status);
        for surface in SURFACES {
            let case = format!("{} against a {status} session", surface.case);
            let answer = infer(
                &emulator,
                surface,
                &session,
                &completion_request("openai/gpt-oss-20b", 12),
                &[],
            )
            .await;
            if accepts {
                assert_eq!(
                    answer.status,
                    200,
                    "case {case:?}: a session in an accepting state is served, got {} {}",
                    answer.status,
                    answer.text()
                );
            } else {
                assert_eq!(
                    (answer.status, answer.error_code(), answer.message()),
                    (
                        409,
                        "ConflictException".to_string(),
                        state::session_cannot_accept_requests(status)
                    ),
                    "case {case:?}: expected the modelled conflict naming the state, got {} \
                     {}",
                    answer.status,
                    answer.text()
                );
            }
        }
    }

    // A session the control plane never created does not exist at all, which is the other
    // answer and not the conflict.
    for surface in SURFACES {
        let answer = infer(
            &emulator,
            surface,
            "never-created",
            &completion_request("openai/gpt-oss-20b", 12),
            &[],
        )
        .await;
        assert_eq!(
            (answer.status, answer.error_code(), answer.message()),
            (
                404,
                "ResourceNotFoundException".to_string(),
                format!("Session not found: never-created-{ACCOUNT}-{REGION}")
            ),
            "case {}: expected the modelled not-found for a name nothing created, got {} {}",
            surface.case,
            answer.status,
            answer.text()
        );
    }
}

/// RULE: the body of a served call is the MODEL's to judge, and a chat completion request
/// names the model that serves it — so a body no `model` can be read from is refused 400
/// `ValidationException` with `model is required`, whatever else it carries, and a body
/// that does name one is served.
#[tokio::test]
async fn a_body_naming_no_model_is_refused_by_the_model() {
    let emulator = Emulator::new();
    let session = "body-validation";
    emulator.create_session(session, "Running");

    // Every form of body no model can be read off: the member missing beside the rest of a
    // real request, an empty object, an empty body, a body that is not JSON, one that is
    // not an object, and one whose member carries no model name.
    let no_model: Vec<(&str, Vec<u8>)> = vec![
        (
            "a request naming every member but the model",
            serde_json::to_vec(&json!({
                "messages": [{"role": "user", "content": "Name one primary color."}],
                "max_tokens": 12,
                "stream": true,
            }))
            .expect("the body serializes"),
        ),
        ("an empty JSON object", b"{}".to_vec()),
        ("no body at all", Vec::new()),
        ("a body that is not JSON", b"not json at all".to_vec()),
        ("a JSON array", b"[{\"model\":\"m\"}]".to_vec()),
        (
            "the member present but empty",
            serde_json::to_vec(&json!({"model": "", "max_tokens": 12}))
                .expect("the body serializes"),
        ),
        (
            "the member present but not a string",
            serde_json::to_vec(&json!({"model": 7, "max_tokens": 12}))
                .expect("the body serializes"),
        ),
    ];

    for surface in SURFACES {
        for (row, body) in &no_model {
            let case = format!("{}: {row}", surface.case);
            let answer = infer(&emulator, surface, session, body, &[]).await;
            assert_eq!(
                (answer.status, answer.error_code(), answer.message()),
                (
                    400,
                    "ValidationException".to_string(),
                    "model is required".to_string()
                ),
                "case {case:?}: expected the model's own refusal, got {} {}",
                answer.status,
                answer.text()
            );
            assert!(
                !answer.text().contains("data: "),
                "case {case:?}: a refusal before streaming starts carries no event, got {}",
                answer.text()
            );
        }

        // The complement: the same request with the member set is served, so the refusal
        // above is about that member and not a blanket one.
        for model in ["openai/gpt-oss-20b", "m", "meta-textgeneration-llama-3-8b"] {
            let case = format!("{}: a request naming the model {model:?}", surface.case);
            let answer = infer(
                &emulator,
                surface,
                session,
                &completion_request(model, 12),
                &[],
            )
            .await;
            assert_eq!(
                answer.status,
                200,
                "case {case:?}: expected the call to be served, got {} {}",
                answer.status,
                answer.text()
            );
        }
    }
}

/// RULE: a served call is answered the completion the chat completion protocol defines,
/// accounting the tokens it really served: `completion_tokens` is above zero and never
/// above the ceiling the body set, the completion reports `length` exactly when that
/// ceiling is what ended it, and `total_tokens` is the two counts added up.
#[tokio::test]
async fn the_completion_accounts_the_tokens_it_served() {
    let emulator = Emulator::new();
    let session = "accounting";
    emulator.create_session(session, "Running");

    for surface in SURFACES {
        // What the model generates under a ceiling far above anything it serves: the whole
        // completion, which every lower ceiling below is a cut of.
        let case = format!("{}: a ceiling above the whole completion", surface.case);
        let answer = infer(
            &emulator,
            surface,
            session,
            &completion_request("openai/gpt-oss-20b", 1_000_000),
            &[],
        )
        .await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: expected the call to be served, got {} {}",
            answer.status,
            answer.text()
        );
        let whole = served(surface, &answer, &case);
        assert!(
            whole.completion_tokens > 0,
            "case {case:?}: a served completion carries tokens, got {}",
            whole.completion_tokens
        );
        let prompt_tokens = whole.prompt_tokens;

        // The lowest ceiling a body can set, one the recorded traffic uses, and one above
        // the whole completion: each is served up to its own ceiling.
        for max_tokens in [1_i64, 12, 4_096] {
            let case = format!("{}: max_tokens {max_tokens}", surface.case);
            let answer = infer(
                &emulator,
                surface,
                session,
                &completion_request("openai/gpt-oss-20b", max_tokens),
                &[],
            )
            .await;
            assert_eq!(
                answer.status,
                200,
                "case {case:?}: expected the call to be served, got {} {}",
                answer.status,
                answer.text()
            );
            let completion = served(surface, &answer, &case);
            assert!(
                completion.completion_tokens > 0 && completion.completion_tokens <= max_tokens,
                "case {case:?}: expected 0 < completion_tokens <= {max_tokens}, got {}",
                completion.completion_tokens
            );
            assert_eq!(
                completion.completion_tokens,
                whole.completion_tokens.min(max_tokens),
                "case {case:?}: expected the whole completion cut to the ceiling, got {}",
                completion.completion_tokens
            );
            assert_eq!(
                completion.prompt_tokens, prompt_tokens,
                "case {case:?}: the same prompt counts the same tokens, got {}",
                completion.prompt_tokens
            );
            assert_eq!(
                completion.total_tokens,
                completion.prompt_tokens + completion.completion_tokens,
                "case {case:?}: total_tokens is the two counts added up, got {}",
                completion.total_tokens
            );
            let expected_reason = if max_tokens < whole.completion_tokens {
                "length"
            } else {
                "stop"
            };
            assert_eq!(
                completion.finish_reason, expected_reason,
                "case {case:?}: a completion the ceiling cut reports length and one inside \
                 it stop, got {:?} for {} token(s)",
                completion.finish_reason, completion.completion_tokens
            );
            assert!(
                !completion.content.is_empty(),
                "case {case:?}: the completion must carry the text it served"
            );
        }

        // A longer prompt is COUNTED rather than guessed: the same call with more prompt
        // text reports more prompt tokens.
        let case = format!("{}: a longer prompt", surface.case);
        let long = serde_json::to_vec(&json!({
            "model": "openai/gpt-oss-20b",
            "messages": [
                {"role": "system", "content": "You answer in one word."},
                {"role": "user", "content": "Name one primary color, and then name another one."},
            ],
            "max_tokens": 4_096,
        }))
        .expect("the body serializes");
        let answer = infer(&emulator, surface, session, &long, &[]).await;
        assert_eq!(
            answer.status,
            200,
            "case {case:?}: expected the call to be served, got {} {}",
            answer.status,
            answer.text()
        );
        let longer = served(surface, &answer, &case);
        assert!(
            longer.prompt_tokens > prompt_tokens,
            "case {case:?}: a longer prompt must count more than the {prompt_tokens} \
             token(s) of the shorter one, got {}",
            longer.prompt_tokens
        );
    }
}

/// RULE: the streaming surface frames the SAME completion the synchronous one answers, as
/// the events `SampleResponseStream` documents: a `text/event-stream` body whose `data:`
/// chunks carry the generated text piece by piece and end with `data: [DONE]`.
#[tokio::test]
async fn the_stream_frames_the_same_completion_the_synchronous_call_answers() {
    let emulator = Emulator::new();
    let session = "framing";
    emulator.create_session(session, "Running");
    let body = completion_request("openai/gpt-oss-20b", 4_096);

    let synchronous = infer(&emulator, SURFACES[0], session, &body, &[]).await;
    let streamed = infer(&emulator, SURFACES[1], session, &body, &[]).await;
    assert_eq!(
        (synchronous.status, streamed.status),
        (200, 200),
        "both surfaces must serve the same request, got {} {} and {} {}",
        synchronous.status,
        synchronous.text(),
        streamed.status,
        streamed.text()
    );
    assert_eq!(
        synchronous.content_type.as_deref(),
        Some("application/json"),
        "case the synchronous surface: expected the media type of the body served, got {:?}",
        synchronous.content_type
    );
    assert_eq!(
        streamed.content_type.as_deref(),
        Some("text/event-stream"),
        "case the streaming surface: expected the streamed media type, got {:?}",
        streamed.content_type
    );

    let one_shot = served(SURFACES[0], &synchronous, "the synchronous surface");
    let chunks = served(SURFACES[1], &streamed, "the streaming surface");
    assert_eq!(
        chunks.content, one_shot.content,
        "the deltas of the stream must join into the text the synchronous call answers, \
         got {:?} and {:?}",
        chunks.content, one_shot.content
    );
    assert_eq!(
        (
            chunks.model.clone(),
            chunks.completion_tokens,
            chunks.finish_reason.clone()
        ),
        (
            one_shot.model.clone(),
            one_shot.completion_tokens,
            one_shot.finish_reason.clone()
        ),
        "both surfaces must report the same model, accounting and finish reason, got {:?} \
         and {:?}",
        (
            &chunks.model,
            chunks.completion_tokens,
            &chunks.finish_reason
        ),
        (
            &one_shot.model,
            one_shot.completion_tokens,
            &one_shot.finish_reason
        )
    );

    // The first chunk of a streamed completion opens the message it is generating, and
    // more than one event carries the text, so the stream really is streamed rather than
    // one chunk with everything in it.
    let events = sse_events(&streamed.body, "the streaming surface");
    let first: Value = serde_json::from_str(&events[0]).expect("the first event is JSON");
    assert_eq!(
        first["choices"][0]["delta"]["role"].as_str(),
        Some("assistant"),
        "the stream must open the message it generates, got {first}"
    );
    assert!(
        events.len() > 4,
        "the completion must arrive as a sequence of events, got {events:?}"
    );
}
