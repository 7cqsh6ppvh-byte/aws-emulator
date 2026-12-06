// SPDX-License-Identifier: CC0-1.0

//! The reader and the evaluator of the rule language, held to what they read and to their own
//! bounds.
//!
//! The suites above ([`super::super::tests`]) hold the VERDICT a rule set produces; these hold
//! the language itself: that the reader refuses text it cannot read rather than guessing at it,
//! that each bound on caller-supplied text is enforced, and that a query resolves what the
//! language says it does.

use super::*;

/// One document the rows below are evaluated over.
fn document() -> Value {
    ::serde_json::json!({
        "Resources": {
            "Queue": {
                "Type": "AWS::SQS::Queue",
                "Properties": { "QueueName": "q", "DelaySeconds": 5 },
            },
            "Bucket": { "Type": "AWS::S3::Bucket", "Properties": {} },
        },
    })
}

/// Text the reader cannot read is REFUSED, with the diagnostic of what stopped it — never read
/// as a rule set that says something else.
///
/// The rows differ along what about the text stops it: its tokens, its grammar, its nesting and
/// its size.
#[test]
fn text_the_reader_cannot_read_is_refused() {
    let rows: Vec<(&str, String)> = vec![
        ("an empty rule", "rule r { }".to_string()),
        ("a rule with no name", "rule { Resources exists }".to_string()),
        ("a rule whose body never closes", "rule r { Resources exists".to_string()),
        ("a let with no query", "let x =".to_string()),
        ("a let with no value", "let x\n".to_string()),
        ("a filter that never closes", "rule r { Resources.*[ Type == 'x' exists }".to_string()),
        ("a group that never closes", "rule r { ( Resources exists }".to_string()),
        ("text that opens with neither let nor rule", "Resources exists".to_string()),
        ("a query starting with a dot", "rule r { .Resources exists }".to_string()),
        ("a % naming no variable", "rule r { % exists }".to_string()),
        ("text that is not tokens at all", "rule r { Resources ~ 1 }".to_string()),
        ("a test that is no test", "rule r { Resources !nothing }".to_string()),
        (
            "more tokens than the reader reads",
            format!("rule r {{ {} }}", "Resources exists\n".repeat(MAX_TOKENS)),
        ),
        (
            "nesting past the bound",
            format!(
                "rule r {{ {}Resources exists{} }}",
                "Resources { ".repeat(MAX_NESTING + 2),
                " }".repeat(MAX_NESTING + 2)
            ),
        ),
    ];
    for (case, text) in rows {
        let read = evaluate(&text, &document());
        assert!(
            read.is_err(),
            "case {case:?}: expected the reader to refuse it, got {read:?}"
        );
        assert!(
            read.as_ref().err().is_some_and(|why| !why.is_empty()),
            "case {case:?}: expected a diagnostic, got {read:?}"
        );
    }
}

/// An evaluation that cannot be carried out within its budget is ABANDONED with the diagnostic
/// of the bound it reached, rather than running on: what a rule set costs is the client's
/// choice, so the budget is what stops it.
#[test]
fn an_evaluation_past_its_budget_is_abandoned() {
    // A document wide enough that a walk of it per rule costs more steps than the budget.
    let wide: Value = ::serde_json::json!({
        "Resources": Value::Object(
            (0..300)
                .map(|at| {
                    (
                        format!("R{at}"),
                        ::serde_json::json!({ "Type": "AWS::SQS::Queue", "Properties": {} }),
                    )
                })
                .collect(),
        ),
    });
    let rules = format!(
        "let all = Resources.*\n{}",
        (0..500)
            .map(|at| format!("rule r{at} {{ %all {{ Properties exists }} }}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let spent = evaluate(&rules, &wide);
    assert!(
        spent
            .as_ref()
            .err()
            .is_some_and(|why| why.contains("steps")),
        "expected the step budget to stop it, got {spent:?}"
    );
    // ...and one step of a query may not resolve an unbounded part of the document either.
    let many: Value = ::serde_json::json!({
        "Resources": Value::Object(
            (0..MAX_RESOLVED + 10)
                .map(|at| (format!("R{at}"), ::serde_json::json!({ "Type": "T" })))
                .collect(),
        ),
    });
    let resolved = evaluate("rule r { Resources.* exists }", &many);
    assert!(
        resolved.is_err(),
        "expected a step resolving more than {MAX_RESOLVED} values to be refused, got \
         {resolved:?}"
    );
}

/// What one evaluation may RETAIN is bounded too, in aggregate across every `let` a rule set
/// states: a binding outlives its statement, so many bindings over the same document are the
/// one way an evaluation could hold more than one step's worth of it.
///
/// The rows differ along how the retention is driven: many bindings of a wide selection, and
/// more statements than a rule set may state.
#[test]
fn what_an_evaluation_retains_is_bounded() {
    let wide: Value = ::serde_json::json!({
        "Resources": Value::Object(
            (0..2_000)
                .map(|at| (format!("R{at}"), ::serde_json::json!({ "Type": "T" })))
                .collect(),
        ),
    });
    // Each binding holds every resource of the document, so the aggregate bound is reached
    // well before the step budget is.
    let bindings = (0..60)
        .map(|at| format!("let b{at} = Resources.*"))
        .collect::<Vec<_>>()
        .join("\n");
    let retained = evaluate(&format!("{bindings}\nrule r {{ %b0 !empty }}"), &wide);
    assert!(
        retained
            .as_ref()
            .err()
            .is_some_and(|why| why.contains("binds more than")),
        "expected the aggregate bound on what the bindings hold to stop it, got {retained:?}"
    );
    // ...and a rule set may not state more statements than the reader reads.
    let many = (0..MAX_STATEMENTS + 10)
        .map(|at| format!("rule r{at} {{ Resources exists }}"))
        .collect::<Vec<_>>()
        .join("\n");
    let stated = evaluate(&many, &wide);
    assert!(
        stated
            .as_ref()
            .err()
            .is_some_and(|why| why.contains("statements") || why.contains("tokens")),
        "expected more than {MAX_STATEMENTS} statements to be refused, got {stated:?}"
    );
}

/// A MEMBERSHIP test costs one comparison per value resolved per literal stated, so both
/// factors are bounded and their product is charged: a rule set that states a maximal list over
/// a maximal resolution is abandoned with the budget's own diagnostic rather than run.
#[test]
fn a_membership_test_is_bounded_in_both_its_factors() {
    // A list longer than one may state is refused as it is read.
    let long = (0..MAX_LITERALS + 1)
        .map(|at| format!("'v{at}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let listed = evaluate(
        &format!("rule r {{ Resources.*.Type in [ {long} ] }}"),
        &document(),
    );
    assert!(
        listed
            .as_ref()
            .err()
            .is_some_and(|why| why.contains("in list")),
        "expected an in list past {MAX_LITERALS} values to be refused, got {listed:?}"
    );
    // ...and the product of a maximal list and a wide resolution is charged to the budget, so
    // the evaluation stops rather than making every comparison.
    let wide: Value = ::serde_json::json!({
        "Resources": Value::Object(
            (0..2_000)
                .map(|at| (format!("R{at}"), ::serde_json::json!({ "Type": "T" })))
                .collect(),
        ),
    });
    let list = (0..MAX_LITERALS)
        .map(|at| format!("'v{at}'"))
        .collect::<Vec<_>>()
        .join(", ");
    let charged = evaluate(
        &format!("rule r {{ Resources.*.Type in [ {list} ] }}"),
        &wide,
    );
    assert!(
        charged
            .as_ref()
            .err()
            .is_some_and(|why| why.contains("steps")),
        "expected the product of the two factors to be charged to the budget, got {charged:?}"
    );
}

/// What one rule set says about one document, per clause: the report names the rules the
/// document did not satisfy and counts the rules that were evaluated at all.
#[test]
fn the_report_names_the_rules_the_document_did_not_satisfy() {
    let report = evaluate(
        "let queues = Resources.*[ Type == 'AWS::SQS::Queue' ]\n\
         rule named_queues { %queues { Properties.QueueName exists } }\n\
         rule delayed_queues { %queues { Properties.DelaySeconds > 10 } }\n\
         rule skipped when Resources.Missing exists { Resources.Missing exists }\n",
        &document(),
    )
    .expect("the rule set is one the reader reads");
    assert_eq!(
        report.failed,
        vec!["delayed_queues".to_string()],
        "expected only the rule the document does not satisfy, got {report:?}"
    );
    assert_eq!(
        report.evaluated, 2,
        "a rule whose when condition does not hold is not evaluated, got {report:?}"
    );
}
