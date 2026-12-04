// SPDX-License-Identifier: CC0-1.0

//! What a `@pattern` clause of this service QUOTES, read as a caller reads it: the expression
//! the service publishes for the member's shape, character for character.
//!
//! RULE under test: a regular-expression clause interpolates the expression this service
//! publishes for the shape the member targets VERBATIM — for a shape published as the model
//! declares it that is the model's own text, the `^`…`$` pair it was written in included — so
//! a validator a caller compiles out of the clause refuses every value the service refused and
//! admits every value it serves. Dropping an anchor from the quoted text turns a whole-value
//! grammar into a substring one, which admits values the service refuses: a caller reading the
//! refusal would then build a validator that disagrees with the very sentence it came from.
//!
//! Which form a shape is published in belongs to the SHAPE rather than to the anchors in the
//! model's text, so the rows span the three forms this service writes — as declared, with the
//! opening anchor alone kept, and with neither anchor — and the rule is asserted over all of
//! them: each clause quotes that shape's published text, and the quoted text refuses what the
//! service refused.
//!
//! The rows differ along what the rule generalises over: the shape (and so the expression),
//! the operation and member path carrying it, the clause form the operation writes (quoting
//! the value, and stating the member alone), the SIZE of the submitted value — several lengths
//! on either side of each published band, which is where a dropped anchor changes the verdict
//! — and the side of the band broken (too short, too long, and inside the band for the other
//! direction).
//!
//! Expressions, from the model unless noted
//! (`smithy_query(query="shape",shape="SessionReason,SessionFilterValue,CommandPluginName,
//! OpsAggregatorType,DocumentARN")`).
//!
//! Every case goes through the front door a client uses — the shared harness in
//! `all/parameter_store.rs` ([`router`], [`call`]) dispatches `POST /` with
//! `X-Amz-Target: AmazonSSM.<Operation>` through the multi-service router.

use regex::Regex;
use serde_json::{json, Value};

use crate::parameter_store::{call, error_code, error_message, router};

/// Where a clause's expression starts, for reading back the text the service quoted.
const PATTERN_REQUIREMENT: &str = "Member must satisfy regular expression pattern: ";

/// A managed-node id every constraint of the session and Run Command planes admits, so a row
/// about another member is refused for that member alone.
const A_NODE_ID: &str = "i-0123456789abcdef0";

/// A command id inside the UUID form the Run Command read holds one to, which nothing minted:
/// the shape of the request is decided before any command is resolved.
const A_COMMAND_ID: &str = "00000000-0000-4000-8000-000000000000";

/// The expression the model declares for a session's `Reason`
/// (`SessionReason`: `length 1..256` with this pattern), which the service publishes as
/// declared.
const SESSION_REASON_EXPRESSION: &str = "^.{1,256}$";

/// The expression the service publishes for a session filter's `value`: the band
/// `SessionFilterValue` is bounded by (`length 1..400`) written as the expression the live
/// service quotes for it (`src/service/refusal/stated_constraints.rs`).
const SESSION_FILTER_VALUE_EXPRESSION: &str = "^.{1,400}$";

/// The expression the service publishes for the step name of a per-node Run Command read:
/// `CommandPluginName` carries a length FLOOR alone in the model, and the live service holds
/// the value to this band (`src/service/refusal/stated_constraints.rs`).
const COMMAND_PLUGIN_NAME_EXPRESSION: &str = "^.{4,128}$";

/// The model's text for `OpsAggregatorType`, which this service publishes with the anchor it
/// opens with and without the one it closes with.
const OPS_AGGREGATOR_TYPE_DECLARED: &str = "^(range|count|sum)$";

/// The model's text for `DocumentARN`, which this service publishes with neither anchor.
const DOCUMENT_NAME_DECLARED: &str = r"^[a-zA-Z0-9_\-.:/]{3,128}$";

/// A value of `length` characters that every expression under test admits each character of,
/// so only the LENGTH of the value puts it outside a band.
fn value_of_length(length: usize) -> String {
    "7".repeat(length)
}

/// The expression a clause quoted, read back out of the sentence: the one clause of the
/// message that states a regular-expression requirement.
fn quoted_expression(case: &str, message: &str) -> String {
    let clause = message
        .split("; ")
        .find(|clause| clause.contains(PATTERN_REQUIREMENT))
        .unwrap_or_else(|| panic!("case {case:?}: expected a pattern clause, got {message:?}"));
    let (_, expression) = clause
        .split_once(PATTERN_REQUIREMENT)
        .unwrap_or_else(|| panic!("case {case:?}: expected a pattern clause, got {message:?}"));
    expression.to_string()
}

/// The quoted expression, compiled the way a caller reading the refusal would compile it.
fn compiled(case: &str, expression: &str) -> Regex {
    Regex::new(expression).unwrap_or_else(|error| {
        panic!("case {case:?}: the quoted expression {expression:?} must compile, got {error}")
    })
}

/// The refusal one call answers, asserting it is this service's 400 `ValidationException`.
async fn refusal(case: &str, operation: &str, body: &Value) -> String {
    let router = router();
    let (status, response) = call(&router, operation, body).await;
    assert_eq!(
        (status, error_code(&response).as_str()),
        (400, "ValidationException"),
        "case {case:?}: expected 400 ValidationException from {operation}, got {status} \
         {response}"
    );
    error_message(&response)
}

/// One member whose published expression WRITES a length band, so a dropped anchor would turn
/// the clause into a requirement any oversized value already meets.
struct Band {
    /// What the row is about.
    case: &'static str,
    /// The operation the value travels to.
    operation: &'static str,
    /// The member path a clause names.
    path: &'static str,
    /// The expression the service publishes for the member's shape.
    expression: &'static str,
    /// The least number of characters the band admits.
    min: usize,
    /// The greatest number of characters the band admits.
    max: usize,
    /// The whole request, carrying `value` in the member under test and nothing else outside
    /// its own constraints.
    request: fn(&str) -> Value,
}

/// The rows: every member of this service whose published expression is a length band written
/// as an expression, each reached through an operation that carries it — one stating the
/// member alone, one stating it inside a list, and one quoting the value it refused.
fn bands() -> Vec<Band> {
    vec![
        Band {
            case: "the reason a session is opened for",
            operation: "StartSession",
            path: "reason",
            expression: SESSION_REASON_EXPRESSION,
            min: 1,
            max: 256,
            request: |value| json!({ "Target": A_NODE_ID, "Reason": value }),
        },
        Band {
            case: "the value a session filter narrows by",
            operation: "DescribeSessions",
            path: "filters.1.member.value",
            expression: SESSION_FILTER_VALUE_EXPRESSION,
            min: 1,
            max: 400,
            request: |value| {
                json!({ "State": "Active", "Filters": [{ "key": "Target", "value": value }] })
            },
        },
        Band {
            case: "the step name a per-node Run Command read asks about",
            operation: "GetCommandInvocation",
            path: "pluginName",
            expression: COMMAND_PLUGIN_NAME_EXPRESSION,
            min: 4,
            max: 128,
            request: |value| {
                json!({
                    "CommandId": A_COMMAND_ID,
                    "InstanceId": A_NODE_ID,
                    "PluginName": value,
                })
            },
        },
    ]
}

/// The lengths a row is refused at: short of the floor and past the ceiling, several of each.
fn refused_lengths(min: usize, max: usize) -> Vec<usize> {
    let mut lengths = vec![0, max + 1, max + 7, 4 * max];
    if min > 1 {
        lengths.push(min - 1);
        lengths.push(1);
    }
    lengths
}

/// The lengths a row is NOT refused at: each published bound and one in between.
fn served_lengths(min: usize, max: usize) -> Vec<usize> {
    vec![min, min + 1, (min + max) / 2, max]
}

/// THE RULE, over the published bands: the clause quotes the band expression with the anchors
/// the service publishes it with, and a validator compiled out of that text refuses the value
/// the service refused — which a text missing either anchor would admit.
#[tokio::test]
async fn a_band_expression_is_quoted_with_the_anchors_that_make_it_a_whole_value_grammar() {
    for Band {
        case,
        operation,
        path,
        expression,
        min,
        max,
        request,
    } in bands()
    {
        for length in refused_lengths(min, max) {
            let value = value_of_length(length);
            let case = &format!("{case} at {length} characters");
            let stated = refusal(case, operation, &request(&value)).await;
            assert!(
                stated.contains(&format!("at '{path}'")),
                "case {case:?}: the refusal states a clause at {path:?}, got {stated:?}"
            );

            let quoted = quoted_expression(case, &stated);
            assert_eq!(
                quoted, expression,
                "case {case:?}: expected the published expression {expression:?}, got {quoted:?}"
            );
            assert!(
                !compiled(case, &quoted).is_match(&value),
                "case {case:?}: the expression the clause quoted ({quoted:?}) must refuse the \
                 value the service refused, but it matched a value of {length} characters"
            );
        }

        // The other direction: a value inside the band is refused for nothing about this
        // member, and the expression the clause publishes admits it.
        let router = router();
        for length in served_lengths(min, max) {
            let value = value_of_length(length);
            let case = &format!("{case} at {length} characters, inside the band");
            assert!(
                compiled(case, expression).is_match(&value),
                "case {case:?}: the published expression {expression:?} must admit a value of \
                 {length} characters"
            );

            let (status, response) = call(&router, operation, &request(&value)).await;
            let refused_here = status == 400
                && error_code(&response) == "ValidationException"
                && error_message(&response).contains(&format!("at '{path}'"));
            assert!(
                !refused_here,
                "case {case:?}: a value inside the published band is refused for nothing about \
                 {path:?}, got {status} {response}"
            );
        }
    }
}

/// THE WHOLE SENTENCE for the member whose band the model itself declares: the envelope, the
/// clause count, the separator and both clauses, over several sizes on either side of the
/// band — the expression quoted exactly as the model wrote it.
#[tokio::test]
async fn a_reason_outside_its_band_states_the_bound_and_the_expression_as_declared() {
    let pattern_clause = format!(
        "Value at 'reason' failed to satisfy constraint: \
         {PATTERN_REQUIREMENT}{SESSION_REASON_EXPRESSION}"
    );

    // (case, the reason the start carries, the clause stated before the expression's)
    let rows: Vec<(String, String, String)> = [257usize, 258, 512, 1024]
        .iter()
        .map(|length| {
            (
                format!("a reason of {length} characters, past the published ceiling"),
                value_of_length(*length),
                "Value at 'reason' failed to satisfy constraint: Member must have length less \
                 than or equal to 256"
                    .to_string(),
            )
        })
        .chain(::std::iter::once((
            "a reason of no characters at all, under the published floor".to_string(),
            String::new(),
            "Value at 'reason' failed to satisfy constraint: Member must have length greater \
             than or equal to 1"
                .to_string(),
        )))
        .collect();

    for (case, reason, bound_clause) in rows {
        let stated = refusal(
            &case,
            "StartSession",
            &json!({ "Target": A_NODE_ID, "Reason": reason }),
        )
        .await;
        let expected = format!("2 validation errors detected: {bound_clause}; {pattern_clause}");
        assert_eq!(
            stated, expected,
            "case {case:?}: expected {expected:?}, got {stated:?}"
        );
    }
}

/// One shape published in a form the model's text is not: what the service quotes, and the
/// model's own text beside it.
struct Published {
    /// What the row is about.
    case: &'static str,
    /// The operation the value travels to.
    operation: &'static str,
    /// The request, carrying a value outside the shape's expression and nothing else.
    request: fn() -> Value,
    /// The value that request put outside the expression.
    value: &'static str,
    /// The model's own text for the shape.
    declared: &'static str,
    /// The text the service publishes for it.
    published: &'static str,
}

/// THE OTHER HALF of the rule: which form a shape is published in belongs to the SHAPE, so a
/// clause quotes that form verbatim — the anchors kept where the service keeps them and
/// dropped where it drops them — and the quoted text still refuses what the service refused.
#[tokio::test]
async fn each_shapes_clause_quotes_the_form_that_shape_is_published_in() {
    let rows = vec![
        Published {
            case: "an aggregator type, published with its opening anchor alone",
            operation: "GetOpsSummary",
            request: || {
                json!({ "Aggregators": [{
                    "AggregatorType": "RANGE",
                    "TypeName": "AWS:OpsItem",
                    "AttributeName": "Status",
                }] })
            },
            value: "RANGE",
            declared: OPS_AGGREGATOR_TYPE_DECLARED,
            published: "^(range|count|sum)",
        },
        Published {
            case: "a document name, published with neither anchor",
            operation: "GetDocument",
            request: || json!({ "Name": "no" }),
            value: "no",
            declared: DOCUMENT_NAME_DECLARED,
            published: r"[a-zA-Z0-9_\-.:/]{3,128}",
        },
        Published {
            case: "a session reason, published exactly as the model declares it",
            operation: "StartSession",
            request: || json!({ "Target": A_NODE_ID, "Reason": "" }),
            value: "",
            declared: SESSION_REASON_EXPRESSION,
            published: SESSION_REASON_EXPRESSION,
        },
    ];

    for Published {
        case,
        operation,
        request,
        value,
        declared,
        published,
    } in rows
    {
        // The published form is the declared text with the anchors this service drops for that
        // shape dropped, and nothing else changed.
        assert!(
            declared.contains(published.trim_start_matches('^')),
            "case {case:?}: the published form {published:?} must be the declared text \
             {declared:?} with anchors dropped"
        );

        let stated = refusal(case, operation, &request()).await;
        let quoted = quoted_expression(case, &stated);
        assert_eq!(
            quoted, published,
            "case {case:?}: expected the published expression {published:?}, got {quoted:?}"
        );
        assert!(
            !compiled(case, &quoted).is_match(value),
            "case {case:?}: the expression the clause quoted ({quoted:?}) must refuse the value \
             the service refused, but it matched {value:?}"
        );
    }
}
