// SPDX-License-Identifier: CC0-1.0

//! What `OptimizePrompt` requires of the PROMPT it is asked to optimize, read before any
//! model catalogue and before any of the event stream is framed.
//!
//! THE RULES UNDER TEST:
//!
//! * a prompt with no character a reader would see carries no prompt at all, and one longer
//!   than the prompt length this operation accepts is past what a model can be asked to
//!   optimize; either is refused with the modelled `ValidationException` (HTTP 400) as an
//!   `application/json` body carrying the sentence the service states for that class — never
//!   with the 200 event stream a served optimization answers, which a client's error handler
//!   has no branch for;
//! * that refusal is decided from the REQUEST alone, so it is the answer whatever
//!   `targetModelId` the request named — a model this emulator publishes, or none at all.
//!
//! The rows span what those rules generalise over: which whitespace the blank prompt is made
//! of, how far past the accepted length the long one is, the shortest and longest prompt the
//! rules admit, and whether the request's target model is one this emulator serves.

use serde_json::{json, Value};

use crate::agent_memory::{Emulator, Reply, ACCOUNT_KEY};

/// The content type of an event-stream body, which a served optimization answers with.
const EVENT_STREAM: &str = "application/vnd.amazon.eventstream";

/// The content type a refusal answers with.
const JSON: &str = "application/json";

/// A model this emulator publishes, so a row refused below is refused for its PROMPT.
const SERVED_MODEL: &str = "amazon.nova-micro-v1:0";

/// The sentence the model documents for this operation's `ValidationException`, which the
/// service states first and then says what was wrong.
const VALIDATION_FAILED: &str =
    "Input validation failed. Check your request parameters and retry the request.";

/// A request body optimizing `prompt` for `target_model_id`.
fn request(prompt: &str, target_model_id: &str) -> Value {
    json!({
        "input": { "textPrompt": { "text": prompt } },
        "targetModelId": target_model_id,
    })
}

/// One `OptimizePrompt` call.
async fn optimize(emulator: &Emulator, body: Value) -> Reply {
    emulator
        .bedrock(ACCOUNT_KEY, "POST", "/optimize-prompt", Some(body))
        .await
}

/// RULE: a prompt carrying no visible character is refused as the malformed input it is,
/// before any stream is opened.
#[tokio::test]
async fn a_prompt_with_nothing_in_it_is_refused_before_the_stream() {
    let expected = format!("{VALIDATION_FAILED} Input Prompt is malformed/empty");

    // Each row is a prompt made only of whitespace: one space (the shortest the modelled
    // `@length` admits), a tab, newlines, and a run of mixed whitespace.
    let rows = [" ", "\t", "\n\n", "   \t\n  ", "\u{a0}"];

    let emulator = Emulator::new();
    for prompt in rows {
        let reply = optimize(&emulator, request(prompt, SERVED_MODEL)).await;
        assert_eq!(
            reply.status,
            400,
            "case {prompt:?}: expected 400, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        assert_eq!(
            reply.content_type, JSON,
            "case {prompt:?}: a refused request must not answer an event stream, got {:?}",
            reply.content_type
        );
        assert_eq!(
            reply.error_code(prompt),
            "ValidationException",
            "case {prompt:?}: expected ValidationException, got {:?}",
            reply.json(prompt)
        );
        assert_eq!(
            reply.message(prompt),
            expected,
            "case {prompt:?}: expected the service's sentence for a malformed prompt, got {:?}",
            reply.message(prompt)
        );
        assert!(
            !reply.header("x-amzn-errortype").is_empty(),
            "case {prompt:?}: a refusal must name its error type in the header"
        );
    }
}

/// RULE: a prompt longer than the length this operation accepts is refused, and the refusal
/// states how long the submitted prompt is — so a client learns both the length it sent and
/// the length that is accepted. A prompt's length is measured in the TOKENS this emulator's
/// one tokenizer counts (the Bedrock Runtime data plane's, which every token count of this
/// emulator is measured by), so the test measures each prompt the same way rather than
/// assuming a character ratio.
#[tokio::test]
async fn a_prompt_past_the_accepted_length_is_refused_naming_its_length() {
    use service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state::count_text_tokens;

    /// The sentence a prompt of `tokens` tokens past the bound earns.
    fn too_long(tokens: u32) -> String {
        format!(
            "{VALIDATION_FAILED} The input you've provided is {tokens} tokens, which exceeds \
             the maximum prompt length of 10000 tokens."
        )
    }

    /// The bound the refusal states, in tokens.
    const MAX_PROMPT_TOKENS: u32 = 10_000;

    // Each row is a prompt, spanning both sides of the bound: a short one, one of about the
    // bound built from a repeated word, and ones of two and four times that many words. Which
    // side of the bound a row falls on is read from the tokenizer, so the rule is asserted
    // against the measure the service uses rather than against a guess at it.
    let rows: [(&str, String); 5] = [
        ("a short prompt", "optimise this report".to_string()),
        (
            "about half the accepted length in words",
            "token ".repeat(5_000),
        ),
        (
            "about the accepted length in words",
            "token ".repeat(MAX_PROMPT_TOKENS as usize),
        ),
        (
            "twice the accepted length in words",
            "token ".repeat(2 * MAX_PROMPT_TOKENS as usize),
        ),
        (
            // Longer words, still inside the `@length` ceiling the model puts on the text
            // (200000 characters), so what refuses this row is the token bound.
            "longer words, past the bound by their token count",
            "optimisation ".repeat(12_000),
        ),
    ];

    let emulator = Emulator::new();
    let mut served = 0usize;
    let mut refused = 0usize;
    for (case, prompt) in rows {
        let tokens = count_text_tokens(&prompt);
        let reply = optimize(&emulator, request(&prompt, SERVED_MODEL)).await;
        if tokens > MAX_PROMPT_TOKENS {
            refused += 1;
            assert_eq!(
                reply.status,
                400,
                "case {case:?} ({tokens} tokens): expected 400, got {} {:?}",
                reply.status,
                String::from_utf8_lossy(&reply.body)
            );
            assert_eq!(
                reply.content_type, JSON,
                "case {case:?}: a refused request must not answer an event stream, got {:?}",
                reply.content_type
            );
            assert_eq!(
                reply.message(case),
                too_long(tokens),
                "case {case:?}: expected the service's sentence naming the prompt's length, \
                 got {:?}",
                reply.message(case)
            );
            continue;
        }
        served += 1;
        assert_eq!(
            reply.status,
            200,
            "case {case:?} ({tokens} tokens): expected the optimization to be served, got {} \
             {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        assert_eq!(
            reply.content_type, EVENT_STREAM,
            "case {case:?}: a served optimization answers an event stream, got {:?}",
            reply.content_type
        );
    }
    assert!(
        served > 0 && refused > 0,
        "the rows must span both sides of the bound: {served} served, {refused} refused"
    );
}

/// RULE: the prompt's own rules are decided from the request alone, so a prompt this
/// operation cannot be asked to optimize is refused for the PROMPT whatever model the
/// request named — including a `targetModelId` naming no model this emulator serves.
#[tokio::test]
async fn the_prompt_is_read_before_the_target_model_is_resolved() {
    let emulator = Emulator::new();
    let blank = format!("{VALIDATION_FAILED} Input Prompt is malformed/empty");

    // (case, the prompt, the target model the request names, the message required)
    let rows: Vec<(&str, String, &str, String)> = vec![
        (
            "a blank prompt beside a model this emulator serves",
            " ".to_string(),
            SERVED_MODEL,
            blank.clone(),
        ),
        (
            "a blank prompt beside a model id in no catalogue",
            " ".to_string(),
            "no-such-model",
            blank.clone(),
        ),
        (
            "a prompt past the accepted length beside a model id in no catalogue",
            "token ".repeat(20_000),
            "no-such-model",
            {
                let prompt = "token ".repeat(20_000);
                let tokens =
                    service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state::count_text_tokens(
                        &prompt,
                    );
                format!(
                    "{VALIDATION_FAILED} The input you've provided is {tokens} tokens, which \
                     exceeds the maximum prompt length of 10000 tokens."
                )
            },
        ),
    ];

    for (case, prompt, target_model_id, message) in rows {
        let reply = optimize(&emulator, request(&prompt, target_model_id)).await;
        assert_eq!(
            reply.status,
            400,
            "case {case:?}: expected 400, got {} {:?}",
            reply.status,
            String::from_utf8_lossy(&reply.body)
        );
        assert_eq!(
            reply.message(case),
            message,
            "case {case:?}: expected the prompt's own refusal, got {:?}",
            reply.message(case)
        );
    }
}
