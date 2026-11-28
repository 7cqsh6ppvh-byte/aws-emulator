// SPDX-License-Identifier: CC0-1.0

//! `#foreach` over a RANGE, and the PROCESSING LIMIT on the iterations one mapping-template
//! evaluation performs, end to end over `EvaluateMappingTemplate`.
//!
//! "Mapping templates are written in the Apache Velocity Template Language (VTL)"
//! (`smithy_query(query="operation", operation="EvaluateMappingTemplate")`), and `error`
//! (`ErrorDetail`) is an OUTPUT member of this operation's 200 response, so every answer about
//! the template is a SERVED call carrying that answer in its body.
//!
//! The two rules asserted here, each over the CLASS it generalises over rather than the one
//! template that exposed the defect:
//!
//! 1. a range expression `[from..to]` is a VALUE of the language — the list of every whole
//!    number from one end to the other, both of them included, counted upwards or downwards as
//!    the ends were written — so a `#foreach` over one iterates exactly those numbers, binding
//!    the loop's own variable, `$velocityCount` and `$foreach` inside the body, and a range
//!    written over ends that are not whole numbers names no list, which iterates nothing;
//! 2. one evaluation performs at most a bounded number of `#foreach` passes (AppSync's
//!    published mapping-template processing limit); an evaluation at that ceiling renders, and
//!    the pass that would exceed it is not run — the call is answered 200 with the service's
//!    processing-limit sentence in `error.message` and no `evaluationResult`.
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

/// Rule 1: a `#foreach` over a range iterates every whole number between the two ends it is
/// written over.
///
/// The rows differ along what the rule generalises over: which direction the range counts, how
/// many elements it has, whether its ends are negative, literal, computed or read out of the
/// context, and whether they are whole numbers at all.
#[tokio::test]
async fn a_foreach_over_a_range_iterates_every_whole_number_between_its_ends() {
    let router = router();

    let argument = r#"{"arguments":{"n":3}}"#;
    let cases: &[(&str, &str, &str, &str)] = &[
        (
            "a range counted upwards",
            "#foreach($i in [1..5])$i,#end",
            "{}",
            "1,2,3,4,5,",
        ),
        (
            "a range of a single element",
            "#foreach($i in [3..3])$i,#end",
            "{}",
            "3,",
        ),
        (
            "a range counted downwards",
            "#foreach($i in [5..1])$i,#end",
            "{}",
            "5,4,3,2,1,",
        ),
        (
            "a range crossing zero from a negative end",
            "#foreach($i in [-2..2])$i,#end",
            "{}",
            "-2,-1,0,1,2,",
        ),
        (
            "a range between two negative ends",
            "#foreach($i in [-1..-3])$i,#end",
            "{}",
            "-1,-2,-3,",
        ),
        (
            "a range whose far end is computed",
            "#set($n = 2)#foreach($i in [$n..$n + 2])$i,#end",
            "{}",
            "2,3,4,",
        ),
        (
            "a range whose far end is read out of the context",
            "#foreach($i in [1..$ctx.arguments.n])$i,#end",
            argument,
            "1,2,3,",
        ),
        (
            // A range is a list of WHOLE numbers, so ends that are not whole numbers name no
            // list: there is nothing to iterate, and the body never runs.
            "a range whose far end is a fraction",
            "[#foreach($i in [1..2.5])$i,#end]",
            "{}",
            "[]",
        ),
        (
            "a range written over strings",
            "[#foreach($i in [\"a\"..\"c\"])$i,#end]",
            "{}",
            "[]",
        ),
        (
            // The range is a value, not loop syntax: it is what a `#set` binds and what the
            // list methods of the language are answered over.
            "a range bound by a #set and rendered as JSON",
            "#set($r = [1..4])$util.toJson($r)",
            "{}",
            "[1,2,3,4]",
        ),
        (
            "the size of a range a #set bound",
            "#set($r = [2..6])$r.size()",
            "{}",
            "5",
        ),
        (
            // A list written out element by element is unaffected: only the `..` between two
            // ends makes a range of them.
            "a list of elements, which is no range",
            "#foreach($i in [1, 3, 5])$i,#end",
            "{}",
            "1,3,5,",
        ),
    ];

    for (case, template, context, expected) in cases {
        let answer = evaluate(&router, template, context).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: a template that renders is a served call, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.body["evaluationResult"].as_str(),
            Some(*expected),
            "case {case:?}: expected the render {expected:?}, got {:?}",
            answer.body
        );
        assert!(
            answer.body["error"].is_null(),
            "case {case:?}: expected no error at all, got {:?}",
            answer.body
        );
    }
}

/// Rule 1's BODY BINDINGS: a pass of a loop over a range binds the loop's variable, the 1-based
/// `$velocityCount` and the `$foreach` that states the position, exactly as a loop over a list
/// does — which is what a template accumulating a counter reads.
#[tokio::test]
async fn a_pass_of_a_range_loop_binds_the_loop_variables() {
    let router = router();

    let answer = evaluate(
        &router,
        "#foreach($i in [10..12])$velocityCount:$i:$foreach.index:$foreach.count:\
         $foreach.hasNext,#end",
        "{}",
    )
    .await;
    assert_eq!(
        (answer.status, answer.body["evaluationResult"].as_str()),
        (
            200,
            Some("1:10:0:1:true,2:11:1:2:true,3:12:2:3:false,")
        ),
        "case a range loop's body bindings: expected each pass to state its own position, got \
         {} {:?}",
        answer.status,
        answer.body
    );

    // The loop's variables are the loop's: what the template held under those names before it
    // stands again after it, so a range loop leaves nothing bound behind.
    let after = evaluate(
        &router,
        "#foreach($i in [1..2])#end[$!{i}][$!{velocityCount}]",
        "{}",
    )
    .await;
    assert_eq!(
        (after.status, after.body["evaluationResult"].as_str()),
        (200, Some("[][]")),
        "case after a range loop: expected the loop's variables to be unbound again, got {} {:?}",
        after.status,
        after.body
    );
}

/// Rule 2: an evaluation that performs at most the ceiling of `#foreach` passes RENDERS, and the
/// accumulated counter is the number of passes it performed.
///
/// The rows differ along how the passes are spent: one range loop at the ceiling, one shorter
/// one, two loops that add up to the ceiling, and a nested pair whose passes multiply — the
/// ceiling is the evaluation's, not one loop's.
#[tokio::test]
async fn an_evaluation_at_the_iteration_ceiling_still_renders() {
    let router = router();

    let half = MAX_ITERATIONS / 2;
    let nested = 4;
    let cases: Vec<(String, String, String)> = vec![
        (
            "one range loop at the ceiling".to_string(),
            format!(
                "#set($n = 0)#foreach($i in [1..{MAX_ITERATIONS}])#set($n = $velocityCount)#end\
                 $util.toJson($n)"
            ),
            MAX_ITERATIONS.to_string(),
        ),
        (
            "one range loop well inside it".to_string(),
            format!(
                "#set($n = 0)#foreach($i in [1..{half}])#set($n = $velocityCount)#end\
                 $util.toJson($n)"
            ),
            half.to_string(),
        ),
        (
            "two loops that add up to the ceiling".to_string(),
            format!(
                "#set($n = 0)#foreach($i in [1..{half}])#set($n = $n + 1)#end\
                 #foreach($i in [1..{half}])#set($n = $n + 1)#end$util.toJson($n)"
            ),
            MAX_ITERATIONS.to_string(),
        ),
        (
            "a nested pair whose passes multiply".to_string(),
            format!(
                "#set($n = 0)#foreach($i in [1..{nested}])#foreach($j in [1..{nested}])\
                 #set($n = $n + 1)#end#end$util.toJson($n)"
            ),
            (nested * nested).to_string(),
        ),
    ];

    for (case, template, expected) in cases {
        let answer = evaluate(&router, &template, r#"{"arguments":{}}"#).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: an evaluation inside the ceiling is a served call, got {} {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            answer.body["evaluationResult"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: expected the render {expected:?}, got {:?}",
            answer.body
        );
        assert!(
            answer.body["error"].is_null(),
            "case {case:?}: expected no error at all, got {:?}",
            answer.body
        );
    }
}

/// Rule 2's REFUSAL: the pass that would take an evaluation past the ceiling is not run, and the
/// call is answered 200 with the service's processing-limit sentence and no `evaluationResult`.
///
/// The rows differ along how the evaluation runs past the ceiling: one pass past it, far past
/// it, past it through a loop over a literal list rather than a range, and past it through two
/// loops neither of which reaches the ceiling on its own.
#[tokio::test]
async fn the_pass_past_the_iteration_ceiling_is_reported_as_a_processing_limit() {
    let router = router();

    let past = MAX_ITERATIONS + 1;
    let far_past = MAX_ITERATIONS * 2;
    let elements: Vec<String> = (1..=past).map(|element| element.to_string()).collect();
    let two_thirds = (MAX_ITERATIONS * 2) / 3;
    let cases: Vec<(String, String)> = vec![
        (
            "one pass past the ceiling".to_string(),
            format!(
                "#set($n = 0)#foreach($i in [1..{past}])#set($n = $velocityCount)#end\
                 $util.toJson($n)"
            ),
        ),
        (
            "far past the ceiling".to_string(),
            format!("#foreach($i in [1..{far_past}])$i#end"),
        ),
        (
            "past it counting downwards".to_string(),
            format!("#foreach($i in [{past}..1])$i#end"),
        ),
        (
            // The ceiling is on the PASSES an evaluation performs, whatever the iterable is
            // written as: a literal list of the same length is held to it too.
            "past it over a literal list".to_string(),
            format!("#foreach($i in [{}])$i#end", elements.join(",")),
        ),
        (
            "past it through two loops, neither past it alone".to_string(),
            format!(
                "#foreach($i in [1..{two_thirds}])$i#end#foreach($i in [1..{two_thirds}])$i#end"
            ),
        ),
    ];

    for (case, template) in cases {
        let answer = evaluate(&router, &template, r#"{"arguments":{}}"#).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: a processing limit is reported in the body, not as a refusal, got {} \
             {:?}",
            answer.status, answer.body
        );
        assert_eq!(
            message(&answer),
            PROCESSING_LIMIT,
            "case {case:?}: expected {PROCESSING_LIMIT:?}, got {:?}",
            message(&answer)
        );
        assert_eq!(
            answer.body["evaluationResult"].as_str(),
            None,
            "case {case:?}: an evaluation that exceeded a processing limit rendered nothing, got \
             {:?}",
            answer.body
        );
    }
}
