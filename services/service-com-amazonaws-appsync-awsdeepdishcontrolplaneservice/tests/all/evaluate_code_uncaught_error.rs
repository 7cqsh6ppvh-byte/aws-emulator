// SPDX-License-Identifier: CC0-1.0

//! How `EvaluateCode` reports an exception that ESCAPED the evaluated function.
//!
//! The rule asserted here, one level above the single request that exposed it: a run the
//! submitted code did not return from because an exception escaped it is a SERVED call (HTTP
//! 200) whose `error.message` is the located, classified diagnostic a JavaScript runtime
//! renders an uncaught exception as — the unit the code is compiled under, the line and the
//! column the raise sits at IN the submitted code, the literal `Uncaught`, the class the error
//! carries, and then the error's own message — and not the message on its own, which says
//! neither where the run stopped nor which kind of failure stopped it. Two things the rule
//! turns on and the rows below span:
//!
//! * every variable part comes from the request: the line and the column from where the
//!   raising expression sits in the submitted `code`, the class from the error raised there,
//!   and the names inside the message from that code and from the evaluated `context`;
//! * the wording is the runtime's: a diagnostic the ENGINE words opens as a sentence, while a
//!   name the submitted code spells — the identifier a `ReferenceError` names — and a message
//!   the CODE worded itself are reported exactly as that code spells them.
//!
//! An error the code REPORTED through the runtime's own helpers (`util.error`,
//! `util.unauthorized`) is not an exception that escaped the run: the code worded it, so it is
//! reported as worded ([`uncaught_rows`]'s counterpart table below).
//!
//! Every assertion goes through the router the production emulator mounts, so these exercise
//! routing, restJson1 (de)serialization, the handler and the embedded engine together.

use serde_json::json;
use smithy_server_runtime::MultiServiceRouter;

// The router, the request helper and the module completion are the crate's shared test
// harness, reused rather than copied.
use super::error_contract::{call, router, Answer};
use super::evaluate_code::{mapping, position_of};

/// The operation's own path: `POST /v1/dataplane-evaluatecode`
/// (`smithy_query(query="operation", operation="EvaluateCode")`).
const PATH: &str = "/v1/dataplane-evaluatecode";

/// The only runtime AppSync supports, as `AppSyncRuntime` requires both its members.
const RUNTIME: (&str, &str) = ("APPSYNC_JS", "1.0.0");

/// Evaluate `code` over `context`, the module completed the way a mapping is defined, and
/// answer both what the emulator answered and the module as it was submitted (the positions a
/// row expects are positions in THAT text).
async fn evaluate(router: &MultiServiceRouter, code: &str, context: &str) -> (Answer, String) {
    let module = mapping(code);
    let body = json!({
        "runtime": {"name": RUNTIME.0, "runtimeVersion": RUNTIME.1},
        "code": module,
        "context": context,
        "function": "request",
    });
    (call(router, "POST", PATH, Some(body)).await, module)
}

/// One row of the uncaught-exception table.
struct Uncaught {
    case: &'static str,
    /// The code the call carries.
    code: &'static str,
    /// The `context` the run is over, which some rows take the failing value from.
    context: &'static str,
    /// The expression the raise happens in, as the code spells it: where THIS text sits in
    /// the submitted module is the position the diagnostic states, so the row writes out no
    /// line or column of its own.
    raised_in: &'static str,
    /// The class the raised error carries.
    class: &'static str,
    /// The message that error words, as the diagnostic states it.
    message: &'static str,
}

/// The rows, spanning what the rule generalises over: which kind of failure raised, where in
/// the code it sits (line, indentation, a frame nested inside another, the module's own body),
/// which class the error carries, and whether the failing value comes from the code or from the
/// evaluated context.
fn uncaught_rows() -> Vec<Uncaught> {
    vec![
        Uncaught {
            case: "a property read off a member the context does not carry",
            code: "export function request(ctx) {\n  return ctx.args.thing.b;\n}\n",
            context: r#"{"args":{}}"#,
            raised_in: "ctx.args.thing.b",
            class: "TypeError",
            message: "Cannot read property 'b' of undefined",
        },
        Uncaught {
            case: "the same read one line further down and indented further",
            code: "export function request(ctx) {\n  const held = ctx.args;\n      \
                   return held.absent.deep;\n}\n",
            context: r#"{"args":{}}"#,
            raised_in: "held.absent.deep",
            class: "TypeError",
            message: "Cannot read property 'deep' of undefined",
        },
        Uncaught {
            case: "a property read off an element the evaluated context has none of",
            code: "export function request(ctx) {\n  return ctx.args.list[0].id;\n}\n",
            context: r#"{"args":{"list":[]}}"#,
            raised_in: "ctx.args.list[0].id",
            class: "TypeError",
            message: "Cannot read property 'id' of undefined",
        },
        Uncaught {
            case: "a name nothing defines, whose identifier the code spells",
            code: "export function request(ctx) {\n  return absentName.x;\n}\n",
            context: "{}",
            raised_in: "absentName",
            class: "ReferenceError",
            message: "absentName is not defined",
        },
        Uncaught {
            case: "an error the code threw itself, worded by the code",
            code: "export function request(ctx) { throw new Error('boom') }",
            context: "{}",
            raised_in: "Error('boom')",
            class: "Error",
            message: "boom",
        },
        Uncaught {
            case: "a method read off a member the context does not carry",
            code: "export function request(ctx) {\n  return ctx.args.n.toFixed(2);\n}\n",
            context: r#"{"args":{}}"#,
            raised_in: "ctx.args.n.toFixed",
            class: "TypeError",
            message: "Cannot read property 'toFixed' of undefined",
        },
        Uncaught {
            case: "a raise inside a function the handler called",
            code: "function reach(held) {\n  return held.inner.value;\n}\n\
                   export function request(ctx) {\n  return reach(ctx.args);\n}\n",
            context: r#"{"args":{}}"#,
            raised_in: "held.inner.value",
            class: "TypeError",
            message: "Cannot read property 'value' of undefined",
        },
        Uncaught {
            case: "a raise in the module's own body, before any function ran",
            code: "throw new Error('at load');\nexport function request(ctx) { return {} }\n",
            context: "{}",
            raised_in: "Error('at load')",
            class: "Error",
            message: "at load",
        },
    ]
}

/// The rule: an exception that escaped the evaluated function is served as the located,
/// classified diagnostic, over the whole table.
#[tokio::test]
async fn an_uncaught_exception_is_served_as_a_located_classified_diagnostic() {
    let router = router();

    for row in uncaught_rows() {
        let case = row.case;
        let (answer, module) = evaluate(&router, row.code, row.context).await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the call itself to be served, got {answer:?}"
        );
        // The position is read out of the submitted module rather than written out here, so
        // the row states WHERE the raise sits and not what the answer should say.
        let (line, column) = position_of(&module, row.raised_in);
        let expected = format!(
            "code.js:{line}:{column}: Uncaught {}: {}",
            row.class, row.message
        );
        assert_eq!(
            answer.body["error"]["message"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: expected {expected:?}, got {answer:?}"
        );
        assert!(
            answer.body.get("evaluationResult").is_none(),
            "case {case:?}: expected no evaluation result for a run that raised, got {answer:?}"
        );
        assert!(
            answer.body["error"].get("codeErrors").is_none(),
            "case {case:?}: expected no code error for a run that COMPILED, got {answer:?}"
        );
    }
}

/// The same rule read the other way: the position the diagnostic states MOVES with the code.
/// One failing expression, submitted at a different place in each row, is reported at the
/// place it was submitted at — so the line and the column cannot be anything this emulator
/// chose.
#[tokio::test]
async fn the_position_follows_the_raise_through_the_submitted_code() {
    let router = router();

    // The rows differ only in the padding around the one expression that raises: how many
    // lines sit above it and how far along its own line it starts.
    let rows: &[(&str, &str)] = &[
        ("on the first line", ""),
        ("one line down", "\n"),
        ("several lines down", "\n\n\n\n"),
        ("several lines down and indented", "\n\n        "),
    ];

    for (case, padding) in rows {
        let code =
            format!("export function request(ctx) {{{padding}  return ctx.args.thing.b;\n}}\n");
        let (answer, module) = evaluate(&router, &code, r#"{"args":{}}"#).await;
        let (line, column) = position_of(&module, "ctx.args.thing.b");
        let expected = format!(
            "code.js:{line}:{column}: Uncaught TypeError: Cannot read property 'b' of undefined"
        );
        assert_eq!(
            answer.body["error"]["message"].as_str(),
            Some(expected.as_str()),
            "case {case:?}: expected {expected:?}, got {answer:?}"
        );
    }
}

/// The counterpart: an error the code REPORTED through the runtime's own helpers is worded by
/// the code, so it is reported as worded — no position, no class and no `Uncaught`, because no
/// exception escaped the run.
#[tokio::test]
async fn an_error_the_code_reported_itself_is_reported_as_worded() {
    let router = router();

    // (case, the code, the message the answer carries)
    let rows: &[(&str, &str, &str)] = &[
        (
            "util.error naming a type",
            "import { util } from '@aws-appsync/utils';\n\
             export function request(ctx) { util.error('id is required', 'Validation') }\n",
            "id is required",
        ),
        (
            "util.error naming nothing else",
            "import { util } from '@aws-appsync/utils';\n\
             export function request(ctx) { util.error('no') }\n",
            "no",
        ),
        (
            "util.unauthorized",
            "import { util } from '@aws-appsync/utils';\n\
             export function request(ctx) { util.unauthorized() }\n",
            "Unauthorized",
        ),
    ];

    for (case, code, expected) in rows {
        let (answer, _) = evaluate(&router, code, "{}").await;
        assert_eq!(
            answer.status, 200,
            "case {case:?}: expected the call itself to be served, got {answer:?}"
        );
        assert_eq!(
            answer.body["error"]["message"].as_str(),
            Some(*expected),
            "case {case:?}: expected the error as the code worded it, got {answer:?}"
        );
    }
}
