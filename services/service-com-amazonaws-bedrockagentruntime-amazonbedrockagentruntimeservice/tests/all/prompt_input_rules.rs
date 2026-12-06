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
//! * the length that bound is read against is the prompt's own, four characters to the
//!   token, and the refusal states it — not what a byte-pair encode of the same text makes
//!   of it, which answers the different question of what a model would be charged for it;
//! * that refusal is decided from the REQUEST alone, so it is the answer whatever
//!   `targetModelId` the request named — a model this emulator publishes, or none at all.
//!
//! The rows span what those rules generalise over: which whitespace the blank prompt is made
//! of, both sides of the exact length boundary, how far past it a long prompt is, how long
//! its words are, whether a character takes one byte or several, and whether the request's
//! target model is one this emulator serves.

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

/// The bound the refusal states, in tokens — the service's maximum prompt length.
const MAX_PROMPT_TOKENS: u32 = 10_000;

/// The characters one token of that bound counts, so a row's side of the bound is computed
/// here the way the service computes it (`state::target_model::prompt_tokens`).
const CHARACTERS_PER_TOKEN: usize = 4;

/// The longest prompt the bound admits, in characters.
const LONGEST_SERVED_CHARACTERS: usize = MAX_PROMPT_TOKENS as usize * CHARACTERS_PER_TOKEN;

/// The sentence a prompt of `tokens` tokens past the bound earns.
fn too_long(tokens: u32) -> String {
    format!(
        "{VALIDATION_FAILED} The input you've provided is {tokens} tokens, which exceeds \
         the maximum prompt length of {MAX_PROMPT_TOKENS} tokens. Shorten your input and \
         try again."
    )
}

/// RULE: a prompt longer than the length this operation accepts is refused, and the refusal
/// states how long the submitted prompt is — so a client learns both the length it sent and
/// the length that is accepted. A prompt's length for that bound is the prompt's CHARACTERS
/// at four to the token, which is how the service reports the length of a prompt it refuses.
#[tokio::test]
async fn a_prompt_past_the_accepted_length_is_refused_naming_its_length() {
    use service_com_amazonaws_bedrockagentruntime_amazonbedrockagentruntimeservice::state::target_model::prompt_tokens;

    // Each row is a prompt, spanning both sides of the bound and what the measure
    // generalises over: how short, both sides of the exact boundary, how far past it, how
    // long the words are, and whether a character takes one byte or several. Which side of
    // the bound a row falls on is computed from its length rather than written down, so the
    // rows and the rule cannot drift apart.
    let rows: [(&str, String); 8] = [
        ("a short prompt", "optimise this report".to_string()),
        (
            "half the accepted length",
            "word ".repeat(LONGEST_SERVED_CHARACTERS / 10),
        ),
        (
            "exactly the longest prompt the bound admits",
            "w".repeat(LONGEST_SERVED_CHARACTERS),
        ),
        (
            "one character past the longest prompt the bound admits",
            "w".repeat(LONGEST_SERVED_CHARACTERS + 1),
        ),
        (
            "a repeated word whose characters are past the bound",
            "word ".repeat(9_000),
        ),
        (
            // Still inside the `@length` ceiling the model puts on the text (200000
            // characters), so what refuses this row is the prompt-length bound.
            "many times the accepted length",
            "optimise this report ".repeat(9_000),
        ),
        (
            // Multi-byte characters: the length is the prompt's characters, so this row
            // takes twice as many bytes as it has characters and is still served.
            "the longest prompt the bound admits, in two-byte characters",
            "é".repeat(LONGEST_SERVED_CHARACTERS),
        ),
        (
            "two-byte characters past the bound",
            "é".repeat(LONGEST_SERVED_CHARACTERS + 4),
        ),
    ];

    let emulator = Emulator::new();
    let mut served = 0usize;
    let mut refused = 0usize;
    for (case, prompt) in rows {
        let tokens = prompt_tokens(&prompt);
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
                reply.error_code(case),
                "ValidationException",
                "case {case:?}: expected ValidationException, got {:?}",
                reply.error_code(case)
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

/// RULE: the length the bound is read against is the prompt's own length at four characters
/// to the token — NOT what a byte-pair encode of the same text makes of it, which is a
/// different measure and (for prose made of short words) a smaller number. A prompt whose
/// encoded length is well inside the bound is therefore still refused when its characters
/// are past it, and the refusal states the length the bound was read against.
#[tokio::test]
async fn the_bound_is_read_against_the_prompt_s_own_length_not_an_encode_of_it() {
    use service_com_amazonaws_bedrockagentruntime_amazonbedrockagentruntimeservice::state::target_model::prompt_tokens;
    use service_com_amazonaws_bedrockruntime_amazonbedrockfrontendservice::state::count_text_tokens;

    // Each row is a prompt a byte-pair encode makes SHORTER than the bound while its own
    // length is past it: repeated short words, each of which an encode spends about one
    // token on, and a long run of one letter, which an encode packs several characters to
    // the token. Each row's two measures are asserted before the call, so a row that stops
    // standing for this class says so rather than passing vacuously.
    let rows: [(&str, String); 3] = [
        ("a repeated short word", "word ".repeat(8_100)),
        ("a repeated longer word", "understanding ".repeat(2_900)),
        (
            "one long run of a single letter",
            "a".repeat(LONGEST_SERVED_CHARACTERS + 1),
        ),
    ];

    let emulator = Emulator::new();
    for (case, prompt) in rows {
        let encoded = count_text_tokens(&prompt);
        let tokens = prompt_tokens(&prompt);
        assert!(
            encoded <= MAX_PROMPT_TOKENS && tokens > MAX_PROMPT_TOKENS,
            "case {case:?}: the row must be inside the bound when encoded and past it by its \
             own length, got {encoded} encoded and {tokens} counted"
        );
        let reply = optimize(&emulator, request(&prompt, SERVED_MODEL)).await;
        assert_eq!(
            reply.status,
            400,
            "case {case:?}: expected 400, got {} {:?}",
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
            "case {case:?}: expected the prompt's own length in the refusal, got {:?}",
            reply.message(case)
        );
        assert!(
            !reply.header("x-amzn-errortype").is_empty(),
            "case {case:?}: a refusal must name its error type in the header"
        );
    }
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
            too_long(service_com_amazonaws_bedrockagentruntime_amazonbedrockagentruntimeservice::state::target_model::prompt_tokens(
                &"token ".repeat(20_000),
            )),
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
