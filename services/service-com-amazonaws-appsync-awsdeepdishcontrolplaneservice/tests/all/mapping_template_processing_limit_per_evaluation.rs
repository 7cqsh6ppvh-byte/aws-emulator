// SPDX-License-Identifier: CC0-1.0

//! The mapping-template PROCESSING LIMIT is counted PER EVALUATION, over
//! `EvaluateMappingTemplate`.
//!
//! "Mapping templates are written in the Apache Velocity Template Language (VTL)"
//! (`smithy_query(query="operation", operation="EvaluateMappingTemplate")`), and `error`
//! (`ErrorDetail`) is an OUTPUT member of this operation's 200 response, so every answer about
//! a template — the render and the limit report alike — is a served call carrying that answer
//! in its body.
//!
//! The rule asserted here: the number of `#foreach` passes AppSync's published mapping-template
//! processing limit allows is a bound on ONE evaluation, so each call starts that count at zero
//! — an evaluation that exceeded the limit is reported with the service's sentence for it and
//! leaves nothing behind (not even the stash it was handed, because nothing ran), and the next
//! evaluation is held to the whole ceiling again whatever the call before it did. Which is why a
//! template at the ceiling renders on every call that submits it, and a template past it is
//! reported on every call that submits it.
//!
//! That the loop itself iterates a range, and that the ceiling stops the pass past it, are
//! asserted by `crate::mapping_template_range_loops`; what this suite pins is that the ceiling
//! carries no state from one call to the next.
//!
//! Every assertion goes through the router the production emulator mounts, so these exercise
//! routing, restJson1 (de)serialization, the handler and the template reader together.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

// The router and the request helper are the crate's shared test harness, reused rather than
// copied.
use super::error_contract::{call, router, Answer};

/// The operation's own path: `POST /v1/dataplane-evaluatetemplate`
/// (`smithy_query(query="operation", operation="EvaluateMappingTemplate")`).
const PATH: &str = "/v1/dataplane-evaluatetemplate";

/// How many `#foreach` passes one evaluation may perform. Source: AppSync's published
/// mapping-template limit on the iterations of a `#foreach` an evaluation performs, which the
/// service holds every evaluation to; asserted at the ceiling and one pass past it below.
const MAX_ITERATIONS: usize = 1_000;

/// AppSync's sentence for an evaluation that exceeded a processing limit, which is wholly fixed
/// text: the limit is the service's, so the report of one carries no value of the template.
const PROCESSING_LIMIT: &str = "A processing limit has been exceeded";

/// How an evaluation that left the stash untouched reports it.
const EMPTY_STASH: &str = "{}";

/// Render `template` over `context` and return what the emulator answered.
async fn evaluate(router: &MultiServiceRouter, template: &str, context: &str) -> Answer {
    call(
        router,
        "POST",
        PATH,
        Some(json!({"template": template, "context": context})),
    )
    .await
}

/// The `error.message` of an answer, or the empty string where it carries none.
fn message(answer: &Answer) -> String {
    answer.body["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// A template accumulating the loop counter over a range of `passes` numbers, counted upwards.
fn counting_up(passes: usize) -> String {
    format!(
        "#set($n = 0)#foreach($i in [1..{passes}])#set($n = $velocityCount)#end$util.toJson($n)"
    )
}

/// Assert one call's answer against what the rule says that evaluation comes to: the render
/// `expected` names, or the processing-limit report where it names none.
fn assert_answer(case: &str, answer: &Answer, expected: Option<&str>) {
    assert_eq!(
        answer.status, 200,
        "case {case:?}: every answer about a template is a served call, got {} {:?}",
        answer.status, answer.body
    );
    match expected {
        Some(rendered) => {
            assert_eq!(
                answer.body["evaluationResult"].as_str(),
                Some(rendered),
                "case {case:?}: expected the render {rendered:?}, got {:?}",
                answer.body
            );
            assert!(
                answer.body["error"].is_null(),
                "case {case:?}: expected no error at all, got {:?}",
                answer.body
            );
        }
        None => {
            assert_eq!(
                message(answer),
                PROCESSING_LIMIT,
                "case {case:?}: expected {PROCESSING_LIMIT:?}, got {:?}",
                answer.body
            );
            assert_eq!(
                answer.body["evaluationResult"].as_str(),
                None,
                "case {case:?}: an evaluation that exceeded a processing limit rendered nothing, \
                 got {:?}",
                answer.body
            );
        }
    }
}

/// The ceiling is ONE evaluation's: a call at it renders and a call past it is reported, in
/// whatever order the calls arrive, because neither call's passes are charged to the other.
///
/// The steps of the script differ along what the rule generalises over: whether the evaluation
/// is at the ceiling or past it, which direction its range counts, whether the passes are spent
/// in one loop, in two, or over a literal list rather than a range, and where in the sequence
/// the call sits — a render straight after a limit report, and a limit report straight after a
/// render.
#[tokio::test]
async fn the_iteration_ceiling_is_counted_per_evaluation() {
    let router = router();

    let past = MAX_ITERATIONS + 1;
    let half = MAX_ITERATIONS / 2;
    let two_thirds = (MAX_ITERATIONS * 2) / 3;
    let elements: Vec<String> = (1..=MAX_ITERATIONS)
        .map(|element| element.to_string())
        .collect();
    let script: Vec<(String, String, Option<String>)> = vec![
        (
            "at the ceiling, first call".to_string(),
            counting_up(MAX_ITERATIONS),
            Some(MAX_ITERATIONS.to_string()),
        ),
        (
            "one pass past the ceiling".to_string(),
            counting_up(past),
            None,
        ),
        (
            // The call the issue's sequence ends on: the limit is per-evaluation, so the
            // template that rendered before the refused one renders again after it.
            "at the ceiling again, straight after the limit report".to_string(),
            counting_up(MAX_ITERATIONS),
            Some(MAX_ITERATIONS.to_string()),
        ),
        (
            "half the ceiling, straight after a full one".to_string(),
            counting_up(half),
            Some(half.to_string()),
        ),
        (
            "past the ceiling counting downwards".to_string(),
            format!("#foreach($i in [{past}..1])$i#end"),
            None,
        ),
        (
            "at the ceiling over a literal list, after a limit report".to_string(),
            format!(
                "#set($n = 0)#foreach($i in [{}])#set($n = $velocityCount)#end$util.toJson($n)",
                elements.join(",")
            ),
            Some(MAX_ITERATIONS.to_string()),
        ),
        (
            "past the ceiling through two loops, neither past it alone".to_string(),
            format!(
                "#foreach($i in [1..{two_thirds}])$i#end#foreach($i in [1..{two_thirds}])$i#end"
            ),
            None,
        ),
        (
            "two loops adding up to exactly the ceiling".to_string(),
            format!(
                "#set($n = 0)#foreach($i in [1..{half}])#set($n = $n + 1)#end\
                 #foreach($i in [1..{half}])#set($n = $n + 1)#end$util.toJson($n)"
            ),
            Some(MAX_ITERATIONS.to_string()),
        ),
        (
            // The pass past the ceiling is not run, so how far past it the loop was WRITTEN
            // decides nothing: a range of any length is counted through until the limit stops
            // it, and the limit is what the call reports.
            "many times past the ceiling".to_string(),
            counting_up(MAX_ITERATIONS * 100),
            None,
        ),
        (
            "past the ceiling once more, at the end of the sequence".to_string(),
            counting_up(past),
            None,
        ),
        (
            "at the ceiling once more, at the end of the sequence".to_string(),
            counting_up(MAX_ITERATIONS),
            Some(MAX_ITERATIONS.to_string()),
        ),
    ];

    for (case, template, expected) in &script {
        let answer = evaluate(&router, template, r#"{"arguments":{}}"#).await;
        assert_answer(case, &answer, expected.as_deref());
    }
}

/// The passes of one evaluation are not charged to the next: the same template at the ceiling
/// renders identically however many times it is submitted, though the calls together perform
/// several times the ceiling.
#[tokio::test]
async fn passes_do_not_accumulate_across_calls() {
    let router = router();

    let template = counting_up(MAX_ITERATIONS);
    let expected = MAX_ITERATIONS.to_string();
    // Enough submissions that their passes together are a multiple of the ceiling, so an
    // evaluation charged anything the calls before it spent would be reported instead.
    for submission in 1..=4 {
        let case = format!("submission {submission} of a template at the ceiling");
        let answer = evaluate(&router, &template, r#"{"arguments":{}}"#).await;
        assert_answer(&case, &answer, Some(expected.as_str()));
    }
}

/// An evaluation that exceeded the ceiling leaves nothing behind: it reports the stash it was
/// HANDED — nothing ran, so nothing it would have written is in it — and the call after it reads
/// the context of its own call alone.
#[tokio::test]
async fn an_evaluation_past_the_ceiling_leaves_the_stash_it_was_handed() {
    let router = router();

    let past = MAX_ITERATIONS + 1;
    // The refused evaluation would write the stash on every pass, so a stash carrying what it
    // wrote would be a pass that ran.
    let writing = format!(
        "#foreach($i in [1..{past}])$util.qr($ctx.stash.put(\"seen\", $velocityCount))#end"
    );

    let refused = evaluate(
        &router,
        &writing,
        r#"{"arguments":{},"stash":{"carried":"in"}}"#,
    )
    .await;
    assert_answer("past the ceiling, writing the stash", &refused, None);
    assert_eq!(
        refused.body["stash"].as_str(),
        Some(r#"{"carried":"in"}"#),
        "case past the ceiling, writing the stash: expected the stash the call handed in, got \
         {:?}",
        refused.body
    );

    // The next call states no stash of its own: it starts from the empty one, not from anything
    // the call before it carried.
    let after = evaluate(
        &router,
        "#set($n = 0)#foreach($i in [1..2])#set($n = $velocityCount)#end$util.toJson($n)",
        r#"{"arguments":{}}"#,
    )
    .await;
    assert_answer(
        "a short loop straight after the limit report",
        &after,
        Some("2"),
    );
    assert_eq!(
        after.body["stash"].as_str(),
        Some(EMPTY_STASH),
        "case a short loop straight after the limit report: expected the empty stash, got {:?}",
        after.body
    );
}
