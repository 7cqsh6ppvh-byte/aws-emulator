// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the generation members that only direct how a MODEL would word its
//! answer, over both routes that generate a response from a knowledge base query —
//! `RetrieveAndGenerate` (`POST /retrieveAndGenerate`) and `RetrieveAndGenerateStream`
//! (`POST /retrieveAndGenerateStream`), which read one and the same request.
//!
//! THE RULE UNDER TEST: an optional member that only directs how a model would WORD its
//! answer — it decides neither which passages the query retrieves nor which of them the
//! response cites — is SERVED, validated against its modelled constraints alone, and the
//! response is the one the same request without that member is answered. No model runs in
//! this emulator, so such a member changes nothing a response reports; refusing it would
//! make the ordinary way of controlling grounded generation unusable and would mask every
//! other member of the same request.
//!
//! The members the rule covers here are `generationConfiguration.promptTemplate` (the prompt
//! a model would be asked, `smithy_query(query="shape",shape="GenerationConfiguration")`),
//! the `inferenceConfig` knobs that steer which tokens such a model would pick,
//! `additionalModelRequestFields` and `performanceConfig`, and the same members of
//! `orchestrationConfiguration` — whose one member that is NOT of this class, a query
//! transformation, splits the prompt into the queries the knowledge base is then asked, and
//! is refused.
//!
//! The rows span what the rule generalises over: the length of the template (up to the
//! published maximum, and one past it), which placeholders it carries, whether it travels
//! beside an inference configuration, which route carries it, and — the member the refusal
//! used to mask — every bound of `numberOfResults`.
//!
//! The harness is the streaming-retrieval one beside this suite
//! (`tests/all/streaming_retrieval.rs`, over the build-time plane, S3 and S3 Vectors), whose
//! router serves the non-streaming route too.

use serde_json::{json, Value};

use crate::sessions::{call, error_code};
use crate::streaming_retrieval::{frame_payloads, generate_request, Knowledge};

/// The modelled `ValidationException` and the status it carries
/// (`smithy_query(query="operation",operation="RetrieveAndGenerate")` -> ValidationException,
/// httpError 400).
const VALIDATION: (&str, u16) = ("ValidationException", 400);

/// The `@length` bounds of `PromptTemplate$textPromptTemplate`
/// (`smithy_query(query="shape",shape="PromptTemplate")` -> length 1..4000, sensitive).
const TEMPLATE_MAX_LENGTH: usize = 4000;

/// The `@range` bounds of `KnowledgeBaseVectorSearchConfiguration$numberOfResults`
/// (`smithy_query(query="shape",shape="KnowledgeBaseVectorSearchConfiguration")` -> range
/// 1..100).
const RESULTS_MIN: i64 = 1;
const RESULTS_MAX: i64 = 100;

/// The query every row of this suite asks, which the suite's knowledge base holds passages
/// for.
const QUERY: &str = "hydraulic pump coolant";

/// A prompt template of `length` characters carrying the `$search_results$` placeholder a
/// generation prompt is documented to include
/// (`smithy_query(query="doc",shape="GenerationConfiguration",member="promptTemplate")`).
fn template_of_length(length: usize) -> String {
    let opening = "Answer from $search_results$ only. ";
    let mut text = String::with_capacity(length);
    text.push_str(opening);
    while text.chars().count() < length {
        text.push('x');
    }
    text.chars().take(length).collect()
}

/// The request body for one query against `knowledge_base_id`, with `knowledge_base` merged
/// into the knowledge-base configuration both routes read.
fn request(knowledge_base_id: &str, knowledge_base: Value) -> Value {
    let mut body = generate_request(QUERY, knowledge_base_id, json!({}));
    for (member, value) in knowledge_base
        .as_object()
        .expect("a knowledge-base configuration is a JSON object")
    {
        body["retrieveAndGenerateConfiguration"]["knowledgeBaseConfiguration"][member] =
            value.clone();
    }
    body
}

/// What a served response reports, with the `sessionId` left out: it is minted per call, so
/// two responses are compared by the text and the citations they carry.
fn answered(case: &str, body: &Value) -> (String, Value) {
    let text = body["output"]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no output.text in {body:?}"))
        .to_string();
    (text, body["citations"].clone())
}

/// RULE: a `promptTemplate` is served on both generation routes, and the response is the one
/// the same request without it is answered.
#[tokio::test]
async fn a_prompt_template_is_served_and_leaves_the_response_unchanged() {
    let knowledge = Knowledge::new("wording-members").await;
    let held = knowledge.knowledge_base_id.clone();

    // The baseline: the same query with no generation configuration at all.
    let (status, baseline) = call(
        knowledge.router(),
        "POST",
        "/retrieveAndGenerate",
        request(&held, json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"no generationConfiguration\": expected the query to be served, got {status} \
         {baseline:?}"
    );
    let expected = answered("no generationConfiguration", &baseline);
    assert!(
        expected
            .1
            .as_array()
            .is_some_and(|citations| !citations.is_empty()),
        "case \"no generationConfiguration\": expected the response to cite the ingested \
         passages, got {baseline:?}"
    );
    let baseline_stream = knowledge
        .generate_stream(request(&held, json!({})))
        .await;
    let expected_frames = frame_payloads("no generationConfiguration", &baseline_stream);

    // (case, the generationConfiguration the request carries)
    let rows: Vec<(&str, Value)> = vec![
        (
            "a template naming the retrieved results",
            json!({ "promptTemplate": { "textPromptTemplate": template_of_length(60) } }),
        ),
        (
            "a template carrying every placeholder a generation prompt may name",
            json!({
                "promptTemplate": {
                    "textPromptTemplate":
                        "Human: $search_results$ $output_format_instructions$\n\nAssistant:",
                },
            }),
        ),
        (
            "a template at the published maximum length",
            json!({
                "promptTemplate": {
                    "textPromptTemplate": template_of_length(TEMPLATE_MAX_LENGTH),
                },
            }),
        ),
        (
            "a template beside the inference configuration of the same member",
            json!({
                "promptTemplate": { "textPromptTemplate": template_of_length(120) },
                "inferenceConfig": {
                    "textInferenceConfig": { "temperature": 0.0, "maxTokens": 300 },
                },
            }),
        ),
        (
            "a template beside the model family's own request fields",
            json!({
                "promptTemplate": { "textPromptTemplate": template_of_length(80) },
                "additionalModelRequestFields": { "top_k": 250 },
                "performanceConfig": { "latency": "standard" },
            }),
        ),
    ];

    for (case, configuration) in rows {
        let body = request(&held, json!({ "generationConfiguration": configuration }));
        let (status, served) = call(
            knowledge.router(),
            "POST",
            "/retrieveAndGenerate",
            body.clone(),
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the query to be served, got {status} {served:?}"
        );
        assert_eq!(
            answered(case, &served),
            expected,
            "case {case:?}: expected the response the request without the member is answered, \
             got {served:?}"
        );

        let streamed = knowledge.generate_stream(body).await;
        assert_eq!(
            streamed.status,
            200,
            "case {case:?}: expected the stream to be served, got {} {:?}",
            streamed.status,
            streamed.message(case)
        );
        assert_eq!(
            frame_payloads(case, &streamed),
            expected_frames,
            "case {case:?}: expected the stream the request without the member is answered"
        );
    }
}

/// RULE (the member's own constraints, which are all that is checked): a
/// `textPromptTemplate` outside its published `@length` is refused at the boundary with the
/// modelled `ValidationException`, stating the member and the requirement and — the member
/// being `@sensitive` — no value at all. The rows sit one past each bound; the bounds
/// themselves are served above.
#[tokio::test]
async fn a_prompt_template_outside_its_published_length_is_refused_at_the_boundary() {
    let knowledge = Knowledge::new("wording-bounds").await;
    let held = knowledge.knowledge_base_id.clone();

    // (case, the template the request carries, the requirement the clause must state)
    let rows: Vec<(&str, String, String)> = vec![
        (
            "a template below the published minimum length",
            String::new(),
            "Member must have length greater than or equal to 1".to_string(),
        ),
        (
            "a template one character past the published maximum length",
            template_of_length(TEMPLATE_MAX_LENGTH + 1),
            format!("Member must have length less than or equal to {TEMPLATE_MAX_LENGTH}"),
        ),
    ];

    for (case, template, requirement) in rows {
        let body = request(
            &held,
            json!({
                "generationConfiguration": {
                    "promptTemplate": { "textPromptTemplate": template },
                },
            }),
        );
        let (status, refused) = call(
            knowledge.router(),
            "POST",
            "/retrieveAndGenerate",
            body.clone(),
        )
        .await;
        assert_eq!(
            (error_code(&refused), status),
            VALIDATION,
            "case {case:?}: expected {VALIDATION:?}, got {status} {refused:?}"
        );
        let message = refused["message"].as_str().unwrap_or_default();
        assert!(
            message.contains("textPromptTemplate") && message.contains(&requirement),
            "case {case:?}: expected a clause naming textPromptTemplate and {requirement:?}, \
             got {message:?}"
        );
        assert!(
            !message.contains("Value '"),
            "case {case:?}: a clause about a sensitive member states no value, got {message:?}"
        );

        let streamed = knowledge.generate_stream(body).await;
        assert_eq!(
            (streamed.error_code(case).as_str(), streamed.status),
            VALIDATION,
            "case {case:?}: expected the stream route to refuse it too, got {} {:?}",
            streamed.status,
            streamed.message(case)
        );
    }
}

/// RULE (the member the refusal used to mask): `numberOfResults` is bounded by the model
/// alone, so every value inside its published range is served — beside a `promptTemplate`,
/// which is where a refusal of the template would have hidden it — and a value outside it is
/// refused with the constraint clause, on both routes.
#[tokio::test]
async fn the_number_of_results_range_is_reachable_beside_a_prompt_template() {
    let knowledge = Knowledge::new("wording-results").await;
    let held = knowledge.knowledge_base_id.clone();

    /// One `numberOfResults` and what it earns: the clause a refusal must state, or `None`
    /// when the value is inside the published range.
    fn clause(value: i64, requirement: &str) -> Option<String> {
        Some(format!(
            "1 validation error detected: Value '{value}' at \
             'retrieveAndGenerateConfiguration.knowledgeBaseConfiguration\
             .retrievalConfiguration.vectorSearchConfiguration.numberOfResults' failed to \
             satisfy constraint: {requirement}"
        ))
    }

    // (case, the value the request carries, the message a refusal must state)
    let rows: Vec<(&str, i64, Option<String>)> = vec![
        ("the published minimum", RESULTS_MIN, None),
        ("a value inside the range", 5, None),
        ("the published maximum", RESULTS_MAX, None),
        (
            "one below the published minimum",
            RESULTS_MIN - 1,
            clause(
                RESULTS_MIN - 1,
                &format!("Member must have value greater than or equal to {RESULTS_MIN}"),
            ),
        ),
        (
            "one past the published maximum",
            RESULTS_MAX + 1,
            clause(
                RESULTS_MAX + 1,
                &format!("Member must have value less than or equal to {RESULTS_MAX}"),
            ),
        ),
    ];

    for (case, value, refused) in rows {
        let body = request(
            &held,
            json!({
                "generationConfiguration": {
                    "promptTemplate": { "textPromptTemplate": template_of_length(90) },
                    "inferenceConfig": {
                        "textInferenceConfig": { "temperature": 0.0, "maxTokens": 300 },
                    },
                },
                "retrievalConfiguration": {
                    "vectorSearchConfiguration": { "numberOfResults": value },
                },
            }),
        );
        let (status, answer) = call(
            knowledge.router(),
            "POST",
            "/retrieveAndGenerate",
            body.clone(),
        )
        .await;
        let streamed = knowledge.generate_stream(body).await;
        match &refused {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected numberOfResults {value} to be served, got {status} \
                     {answer:?}"
                );
                let citations = answer["citations"].as_array().unwrap_or_else(|| {
                    panic!("case {case:?}: no citations in {answer:?}")
                });
                assert!(
                    !citations.is_empty() && citations.len() <= value as usize,
                    "case {case:?}: expected at most {value} cited passages and at least one, \
                     got {}",
                    citations.len()
                );
                assert_eq!(
                    streamed.status,
                    200,
                    "case {case:?}: expected the stream to be served, got {} {:?}",
                    streamed.status,
                    streamed.message(case)
                );
            }
            Some(message) => {
                assert_eq!(
                    (error_code(&answer), status),
                    VALIDATION,
                    "case {case:?}: expected {VALIDATION:?}, got {status} {answer:?}"
                );
                assert_eq!(
                    answer["message"].as_str(),
                    Some(message.as_str()),
                    "case {case:?}: expected the constraint clause of the bound, got {answer:?}"
                );
                assert_eq!(
                    (streamed.error_code(case).as_str(), streamed.status),
                    VALIDATION,
                    "case {case:?}: expected the stream route to refuse it too, got {} {:?}",
                    streamed.status,
                    streamed.message(case)
                );
                assert_eq!(
                    streamed.message(case),
                    *message,
                    "case {case:?}: expected the stream route to state the same clause, got {:?}",
                    streamed.message(case)
                );
            }
        }
    }
}

/// RULE (the one member of the same configuration that is NOT of this class): an
/// `additionalModelRequestFields` entry names a parameter of the MODEL's own inference
/// request, so a name that model's request does not declare is one the model rejects when it
/// is asked to generate — the generation fails with the modelled `ValidationException`
/// stating the model's own refusal, rather than reporting a response that model would never
/// have answered. The failure happens once the delivery has begun, so the streaming route
/// carries it as the `validationException` member its `@streaming` union declares.
///
/// The rows span what the rule generalises over: a parameter the model's own request
/// declares (served), a parameter of ANOTHER model family's request, a name no family
/// declares, and such a name beside a parameter the model does understand.
#[tokio::test]
async fn a_model_parameter_the_model_does_not_declare_fails_the_generation() {
    let knowledge = Knowledge::new("wording-parameters").await;
    let held = knowledge.knowledge_base_id.clone();

    // The suite's responses are generated against an Anthropic Claude model, whose request
    // declares `top_k` beside the parameters the API models itself; `topK` is Amazon Nova's
    // spelling of the same idea and `presence_penalty` is the OpenAI-compatible envelope's,
    // so neither is a parameter of THIS model's request (the per-family parameters of
    // "Inference request parameters and response fields for foundation models" in the Amazon
    // Bedrock User Guide, which the Bedrock Runtime plane of this emulator carries).
    //
    // (case, the fields the request carries, the parameter the refusal must name — `None`
    // when the model understands them all)
    let rows: Vec<(&str, Value, Option<&str>)> = vec![
        (
            "a parameter this model's own request declares",
            json!({ "top_k": 250 }),
            None,
        ),
        (
            "two parameters this model's own request declares",
            json!({ "top_k": 10, "metadata": { "user_id": "ops" } }),
            None,
        ),
        (
            "another model family's spelling of the same parameter",
            json!({ "topK": 20 }),
            Some("topK"),
        ),
        (
            "a parameter of the OpenAI-compatible envelope",
            json!({ "presence_penalty": 0.5 }),
            Some("presence_penalty"),
        ),
        (
            "a name no model's request declares",
            json!({ "not_a_real_parameter": true }),
            Some("not_a_real_parameter"),
        ),
        (
            "an undeclared name beside one the model understands",
            json!({ "top_k": 250, "not_a_real_parameter": 1 }),
            Some("not_a_real_parameter"),
        ),
    ];

    for (case, fields, rejected) in rows {
        let body = request(
            &held,
            json!({
                "generationConfiguration": {
                    "promptTemplate": { "textPromptTemplate": template_of_length(70) },
                    "additionalModelRequestFields": fields,
                },
            }),
        );
        let (status, answer) = call(
            knowledge.router(),
            "POST",
            "/retrieveAndGenerate",
            body.clone(),
        )
        .await;
        let streamed = knowledge.generate_stream(body).await;
        match rejected {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the query to be served, got {status} {answer:?}"
                );
                assert_eq!(
                    streamed.status,
                    200,
                    "case {case:?}: expected the stream to be served, got {} {:?}",
                    streamed.status,
                    streamed.message(case)
                );
                let members: Vec<String> = frame_payloads(case, &streamed)
                    .into_iter()
                    .map(|(member, _)| member)
                    .collect();
                assert!(
                    members.iter().any(|member| member == "output"),
                    "case {case:?}: expected the generated output on the stream, got {members:?}"
                );
            }
            Some(parameter) => {
                // The sentence is the MODEL's own request validator's, under this plane's
                // report of the inference call that answered it: the tail names that call's
                // own id, which is minted per call, so what is pinned is the fixed text
                // around it.
                let refusal = format!(
                    "The model returned the following errors: Malformed input request: #: \
                     extraneous key [{parameter}] is not permitted, please reformat your \
                     input and try again. (Service: BedrockRuntime, Status Code: 400, \
                     Request ID: "
                );
                assert_eq!(
                    (error_code(&answer), status),
                    VALIDATION,
                    "case {case:?}: expected {VALIDATION:?}, got {status} {answer:?}"
                );
                let message = answer["message"].as_str().unwrap_or_default();
                assert!(
                    message.starts_with(&refusal) && message.ends_with(')'),
                    "case {case:?}: expected {refusal:?} followed by the id of the call, got \
                     {message:?}"
                );

                // The streaming delivery carries the same failure in band: an exception
                // frame of the member the modelled stream declares, and no output event,
                // because nothing was generated.
                assert_eq!(
                    streamed.status,
                    200,
                    "case {case:?}: a failure once the stream has begun is delivered on the \
                     stream, got {} {:?}",
                    streamed.status,
                    streamed.message(case)
                );
                let frames = streamed.frames(case);
                let members: Vec<&str> = frames.iter().map(|frame| frame.name.as_str()).collect();
                assert_eq!(
                    members,
                    vec!["validationException"],
                    "case {case:?}: expected the failure as the only event of the stream"
                );
                assert_eq!(
                    frames[0].message_type, "exception",
                    "case {case:?}: an in-band modelled error travels as an exception frame, \
                     got {:?}",
                    frames[0].message_type
                );
                let streamed_message = frames[0].payload["message"].as_str().unwrap_or_default();
                assert!(
                    streamed_message.starts_with(&refusal) && streamed_message.ends_with(')'),
                    "case {case:?}: expected {refusal:?} followed by the id of the call, got \
                     {streamed_message:?}"
                );
                // The id of the inference call is that call's own, so two answers of the
                // same refusal do not report one id.
                assert_ne!(
                    message, streamed_message,
                    "case {case:?}: expected each answer to report the call behind it, got \
                     {message:?} twice"
                );
                // The session the turn was made in is still reported, as the modelled
                // member requires, and it is one this service really holds: reading it back
                // through `GetSession` would be another operation's test, so what is pinned
                // here is that the stream names one at all.
                assert!(
                    streamed
                        .header("x-amzn-bedrock-knowledge-base-session-id")
                        .is_some_and(|session| !session.is_empty()),
                    "case {case:?}: expected the stream to report the session the turn was \
                     made in"
                );
            }
        }
    }
}

/// RULE (the same rule one member up): of the pre-retrieval configuration, what only directs
/// how a model would read and word the prompt is served and leaves the response unchanged,
/// while the member that would change WHICH queries the knowledge base is asked — a query
/// transformation, which splits the prompt into queries of its own — is refused with the
/// modelled `ValidationException` naming it.
#[tokio::test]
async fn an_orchestration_is_served_unless_it_asks_for_a_query_transformation() {
    let knowledge = Knowledge::new("wording-orchestration").await;
    let held = knowledge.knowledge_base_id.clone();

    let (status, baseline) = call(
        knowledge.router(),
        "POST",
        "/retrieveAndGenerate",
        request(&held, json!({})),
    )
    .await;
    assert_eq!(
        status, 200,
        "case \"no orchestrationConfiguration\": expected the query to be served, got {status} \
         {baseline:?}"
    );
    let expected = answered("no orchestrationConfiguration", &baseline);

    // (case, the orchestrationConfiguration the request carries, the member a refusal must
    // name)
    let rows: Vec<(&str, Value, Option<&str>)> = vec![
        (
            "a template the model would be asked before retrieval",
            json!({
                "promptTemplate": {
                    "textPromptTemplate":
                        "$conversation_history$ $output_format_instructions$",
                },
            }),
            None,
        ),
        (
            "the inference knobs of that same step",
            json!({
                "inferenceConfig": { "textInferenceConfig": { "topP": 0.9 } },
                "additionalModelRequestFields": { "top_k": 10 },
                "performanceConfig": { "latency": "optimized" },
            }),
            None,
        ),
        (
            "a query transformation, which splits the prompt into other queries",
            json!({ "queryTransformationConfiguration": { "type": "QUERY_DECOMPOSITION" } }),
            Some("queryTransformationConfiguration"),
        ),
        (
            "a query transformation beside the members that only word the prompt",
            json!({
                "promptTemplate": { "textPromptTemplate": "$conversation_history$" },
                "queryTransformationConfiguration": { "type": "QUERY_DECOMPOSITION" },
            }),
            Some("queryTransformationConfiguration"),
        ),
    ];

    for (case, orchestration, refused_member) in rows {
        let body = request(&held, json!({ "orchestrationConfiguration": orchestration }));
        let (status, answer) = call(
            knowledge.router(),
            "POST",
            "/retrieveAndGenerate",
            body.clone(),
        )
        .await;
        match refused_member {
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the query to be served, got {status} {answer:?}"
                );
                assert_eq!(
                    answered(case, &answer),
                    expected,
                    "case {case:?}: expected the response the request without the member is \
                     answered, got {answer:?}"
                );
            }
            Some(member) => {
                assert_eq!(
                    (error_code(&answer), status),
                    VALIDATION,
                    "case {case:?}: expected {VALIDATION:?}, got {status} {answer:?}"
                );
                assert!(
                    answer["message"]
                        .as_str()
                        .is_some_and(|message| message.contains(member)),
                    "case {case:?}: the refusal must name {member:?}, got {answer:?}"
                );
            }
        }

        let streamed = knowledge.generate_stream(body).await;
        match refused_member {
            None => assert_eq!(
                streamed.status,
                200,
                "case {case:?}: expected the stream to be served, got {} {:?}",
                streamed.status,
                streamed.message(case)
            ),
            Some(_) => assert_eq!(
                (streamed.error_code(case).as_str(), streamed.status),
                VALIDATION,
                "case {case:?}: expected the stream route to refuse it too, got {} {:?}",
                streamed.status,
                streamed.message(case)
            ),
        }
    }
}
