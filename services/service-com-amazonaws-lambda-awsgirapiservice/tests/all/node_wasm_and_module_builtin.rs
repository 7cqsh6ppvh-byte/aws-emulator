// SPDX-License-Identifier: CC0-1.0

//! What a managed `nodejs*` runtime answers a handler that uses WebAssembly, and a handler
//! that builds its own `require` out of `node:module`, over the wire.
//!
//! RULE: the managed node runtimes are stock Node.js, so both names a handler reaches for
//! here are part of what the runtime promises — the `WebAssembly` global, where a module the
//! handler hands it is COMPILED and its exported functions COMPUTE while a buffer that is no
//! module is refused with a `CompileError`, and the `node:module` builtin, whose
//! `createRequire` hands back the `require` a module at that file would have, resolving the
//! node builtins and the handler's own files and failing for a module that is nowhere with
//! the module-not-found error naming THAT module.
//!
//! Both halves cost the handler everything when they are absent: a `WebAssembly` reference
//! fails at the first line that touches it, and an unresolvable `node:module` import fails
//! the module body, so the handler is never entered at all.
//!
//! The rows differ along what each rule generalises over. For WebAssembly: the value TYPE
//! the module computes in (`i32`, `i64` — which the specification converts to a `bigint` —
//! and `f64`), the arguments one call carries (both signs, zero, the bounds of the type and a
//! sum that wraps it), the ways a buffer is no module (a bad magic word, a truncated
//! header, an unknown version), and the two ways a module does not stop on its own (a loop
//! that never ends, a function that calls itself without end), which the interpreter's own
//! bounds stop. For `node:module`: what the built `require` is asked for (a bare builtin, a
//! `node:`-spelled builtin, the handler's own sibling file, a file that is nowhere) and the
//! filename `createRequire` is given (an absolute path, a `file:` URL, a relative path that
//! names none).
//!
//! The WebAssembly modules are assembled BYTE BY BYTE as the binary format states them, in
//! the handler itself, so what each one computes is the module's own body and not something
//! this suite arranged. Every suite RUNS a handler, so each takes the target's one
//! invocation stream ([`crate::invoke_request_id::one_invocation_stream_at_a_time`]).

use std::sync::Arc;

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::event_source_mapping_role_access::given_role;
use crate::event_source_mappings::{await_function_active, call, call_signed_by, router_on};

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// The `Runtime` the functions of this suite carry: a managed node runtime, which is what
/// promises both names under test.
const RUNTIME: &str = "nodejs22.x";

/// The handler that uses WebAssembly: its module body assembles three modules as the binary
/// format states them, and the handler compiles, instantiates and CALLS each of them.
const WASM_HANDLER: &str = r#"
'use strict';

// Each module is written out section by section, as the binary format states it: the magic
// word and the version, then the type, function, export and code sections.
//
// (module (func (export "add") (param i32 i32) (result i32) local.get 0 local.get 1 i32.add))
const ADD = Uint8Array.from([
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
    0x01, 0x07, 0x01, 0x60, 0x02, 0x7f, 0x7f, 0x01, 0x7f,
    0x03, 0x02, 0x01, 0x00,
    0x07, 0x07, 0x01, 0x03, 0x61, 0x64, 0x64, 0x00, 0x00,
    0x0a, 0x09, 0x01, 0x07, 0x00, 0x20, 0x00, 0x20, 0x01, 0x6a, 0x0b,
]);

// (module (func (export "answer") (result i64) i64.const 42))
const ANSWER = Uint8Array.from([
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
    0x01, 0x05, 0x01, 0x60, 0x00, 0x01, 0x7e,
    0x03, 0x02, 0x01, 0x00,
    0x07, 0x0a, 0x01, 0x06, 0x61, 0x6e, 0x73, 0x77, 0x65, 0x72, 0x00, 0x00,
    0x0a, 0x06, 0x01, 0x04, 0x00, 0x42, 0x2a, 0x0b,
]);

// (module (func (export "half") (param f64) (result f64) local.get 0 f64.const 0.5 f64.mul))
const HALF = Uint8Array.from([
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
    0x01, 0x06, 0x01, 0x60, 0x01, 0x7c, 0x01, 0x7c,
    0x03, 0x02, 0x01, 0x00,
    0x07, 0x08, 0x01, 0x04, 0x68, 0x61, 0x6c, 0x66, 0x00, 0x00,
    0x0a, 0x10, 0x01, 0x0e, 0x00, 0x20, 0x00, 0x44,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xe0, 0x3f, 0xa2, 0x0b,
]);

// The buffers that are no module at all, each named by what is wrong with it.
const NOT_MODULES = {
    'a bad magic word': Uint8Array.from([0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00]),
    'a truncated header': Uint8Array.from([0x00, 0x61, 0x73]),
    'an unknown version': Uint8Array.from([0x00, 0x61, 0x73, 0x6d, 0x09, 0x00, 0x00, 0x00]),
    'no bytes at all': Uint8Array.from([]),
};

// What a rejected compilation reports: the error's own class, whether it is an `Error` and a
// `CompileError`, and whether its message says anything at all.
async function refusalOf(bytes) {
    try {
        await WebAssembly.compile(bytes);
    } catch (error) {
        return {
            name: error.name,
            isError: error instanceof Error,
            isCompileError: error instanceof WebAssembly.CompileError,
            message: String(error.message),
        };
    }
    return { name: 'not-refused', isError: false, isCompileError: false, message: '' };
}

exports.handler = async (event) => {
    const { module: addModule, instance: add } = await WebAssembly.instantiate(ADD);
    const answer = await WebAssembly.instantiate(new WebAssembly.Module(ANSWER));
    const half = new WebAssembly.Instance(new WebAssembly.Module(HALF));

    const refusals = {};
    for (const [named, bytes] of Object.entries(NOT_MODULES)) {
        refusals[named] = await refusalOf(bytes);
    }

    return {
        // One sum per pair the event carries, computed by the module's own body.
        sums: event.pairs.map((pair) => add.exports.add(pair[0], pair[1])),
        // The `i64` the second module returns, which the specification hands back as a
        // `bigint`: reported as its own decimal text, since JSON carries no `bigint`.
        answer: String(answer.exports.answer()),
        answerIsBigInt: typeof answer.exports.answer() === 'bigint',
        // One halving per number the event carries.
        halves: event.numbers.map((number) => half.exports.half(number)),
        declaredExports: WebAssembly.Module.exports(addModule),
        declaredImports: WebAssembly.Module.imports(addModule),
        validated: {
            'the module itself': WebAssembly.validate(ADD),
            'a bad magic word': WebAssembly.validate(NOT_MODULES['a bad magic word']),
            'a truncated header': WebAssembly.validate(NOT_MODULES['a truncated header']),
        },
        refusals,
        isModule: addModule instanceof WebAssembly.Module,
        isInstance: add instanceof WebAssembly.Instance,
    };
};
"#;

/// The handler that drives a module the interpreter has to STOP: one whose exported function
/// loops without end, and one whose exported function calls itself without end.
const WASM_BOUNDS_HANDLER: &str = r#"
'use strict';

// (module (func (export "spin") (loop (br 0))))
const SPIN = Uint8Array.from([
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
    0x01, 0x04, 0x01, 0x60, 0x00, 0x00,
    0x03, 0x02, 0x01, 0x00,
    0x07, 0x08, 0x01, 0x04, 0x73, 0x70, 0x69, 0x6e, 0x00, 0x00,
    0x0a, 0x09, 0x01, 0x07, 0x00, 0x03, 0x40, 0x0c, 0x00, 0x0b, 0x0b,
]);

// (module (func (export "deep") (call 0)))
const DEEP = Uint8Array.from([
    0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00,
    0x01, 0x04, 0x01, 0x60, 0x00, 0x00,
    0x03, 0x02, 0x01, 0x00,
    0x07, 0x08, 0x01, 0x04, 0x64, 0x65, 0x65, 0x70, 0x00, 0x00,
    0x0a, 0x06, 0x01, 0x04, 0x00, 0x10, 0x00, 0x0b,
]);

const MODULES = { 'a loop that never ends': [SPIN, 'spin'], 'endless recursion': [DEEP, 'deep'] };

exports.handler = async () => {
    const stopped = {};
    for (const [named, held] of Object.entries(MODULES)) {
        const { instance } = await WebAssembly.instantiate(held[0]);
        try {
            instance.exports[held[1]]();
            stopped[named] = { name: 'not-stopped', isRuntimeError: false, message: '' };
        } catch (error) {
            stopped[named] = {
                name: error.name,
                isRuntimeError: error instanceof WebAssembly.RuntimeError,
                message: String(error.message),
            };
        }
    }
    return stopped;
};
"#;

/// The ES module handler that builds its own `require`: its module body imports
/// `node:module`, which is what an ESM handler needing a CommonJS dependency does.
const CREATE_REQUIRE_HANDLER: &str = r#"
import { createRequire } from 'node:module';
import loader from 'node:module';

const required = createRequire(import.meta.url);

// What a `require` that resolved nothing reports: the first line of its message, which names
// the module that could not be found, and the code node classifies it under.
function missing(specifier) {
    try {
        required(specifier);
    } catch (error) {
        return {
            message: String(error.message).split('\n')[0],
            code: String(error.code),
        };
    }
    return { message: 'not-refused', code: 'not-refused' };
}

export const handler = async () => {
    const path = required('path');
    const os = required('node:os');
    const own = required('./helper.js');

    // A filename that is no absolute path and no file URL names no directory to resolve
    // from, which is the one thing `createRequire` refuses.
    let refusedFilename = 'not-refused';
    try {
        createRequire('helper.js');
    } catch (error) {
        refusedFilename = String(error.code);
    }
    // The same require, built from the plain path rather than from the module's own URL.
    const fromPath = createRequire('/var/task/index.mjs')('./helper.js').twice(4);

    return {
        joined: path.join('answers', 'one', '..', 'two.json'),
        eolIsString: typeof os.EOL === 'string',
        ownModule: own.twice(21),
        fromPath: fromPath,
        missingLocal: missing('./nowhere.js'),
        missingPackage: missing('left-pad'),
        isBuiltin: {
            path: loader.isBuiltin('path'),
            'node:path': loader.isBuiltin('node:path'),
            'left-pad': loader.isBuiltin('left-pad'),
        },
        builtinsCarryPath: loader.builtinModules.indexOf('path') >= 0,
        refusedFilename: refusedFilename,
        requireIsFunction: typeof required === 'function',
    };
};
"#;

/// The CommonJS file the ES module handler requires through the require it built.
const HELPER: &str = "exports.twice = (n) => n * 2;\n";

/// The emulator this suite drives: the Lambda service and the services a create and an
/// invocation reach, on one engine.
fn emulator() -> MultiServiceRouter {
    let engine = Arc::new(engine::InMemoryEngine::new());
    let mut router = router_on(&engine);
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router
}

/// Create the function `name` out of `entries`, running as `role_arn`.
async fn given_function(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    role_arn: &str,
    handler: &str,
    entries: &[(&str, &str)],
) {
    let created = call(
        router,
        "POST",
        FUNCTIONS_URI,
        &json!({
            "FunctionName": name,
            "Role": role_arn,
            "Runtime": RUNTIME,
            "Handler": handler,
            "Timeout": 60,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD
                    .encode(crate::node_invoke_run::package(entries)),
            },
        }),
    )
    .await;
    assert_eq!(
        created.status,
        201,
        "case {case:?}: expected CreateFunction to answer 201, got {} {}",
        created.status,
        created.text()
    );
    await_function_active(router, case, name).await;
}

/// Invoke `name` with `event` and answer what the run reported, failing the case when the
/// handler itself failed — which is what an absent global or an unresolvable import does.
async fn invoked(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    event: &Value,
) -> Value {
    let answered = call_signed_by(
        router,
        None,
        "POST",
        &format!("{FUNCTIONS_URI}/{name}/invocations"),
        event,
        &[],
    )
    .await;
    assert_eq!(
        answered.status,
        200,
        "case {case:?}: expected HTTP 200 from Invoke, got {} {}",
        answered.status,
        answered.text()
    );
    assert_eq!(
        answered.header("x-amz-function-error"),
        None,
        "case {case:?}: the handler must run to completion, got {}",
        answered.text()
    );
    answered.json()
}

/// RULE: a module a handler hands `WebAssembly` is compiled and its exported functions
/// compute — so every sum, every constant and every product below is the arithmetic the
/// module's own body performs — and a buffer that is no module is refused with a
/// `CompileError`.
#[tokio::test]
async fn a_handler_compiles_a_webassembly_module_and_its_exports_compute() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let case = "a handler using the WebAssembly global";
    let router = emulator();
    let role = given_role(&router, case, "node-wasm-role", None).await;
    let function = "node-wasm-handler";
    given_function(
        &router,
        case,
        function,
        &role,
        "index.handler",
        &[("index.js", WASM_HANDLER)],
    )
    .await;

    // (case, the two arguments, the sum the module's own body computes)
    let sums: &[(&str, [i64; 2], i64)] = &[
        ("two positives", [2, 3], 5),
        ("zero and zero", [0, 0], 0),
        ("a negative and a positive", [-7, 4], -3),
        ("at the type's maximum", [2_147_483_647, 0], 2_147_483_647),
        ("at the type's minimum", [-2_147_483_648, 0], -2_147_483_648),
        ("a sum that wraps the type", [2_147_483_647, 1], -2_147_483_648),
    ];
    // (case, the number, the half the module's own body computes)
    let halves: &[(&str, f64, f64)] = &[
        ("a positive number", 8.0, 4.0),
        ("zero", 0.0, 0.0),
        ("a negative number", -3.0, -1.5),
        ("a number that halves to a fraction", 1.0, 0.5),
    ];

    let reported = invoked(
        &router,
        case,
        function,
        &json!({
            "pairs": sums.iter().map(|(_, args, _)| args.to_vec()).collect::<Vec<Vec<i64>>>(),
            "numbers": halves.iter().map(|(_, number, _)| *number).collect::<Vec<f64>>(),
        }),
    )
    .await;

    for (index, (row, args, sum)) in sums.iter().enumerate() {
        let computed = reported["sums"][index].as_i64();
        assert_eq!(
            computed,
            Some(*sum),
            "case {row:?}: expected the module's own sum of {args:?} to be {sum}, got {:?}",
            reported["sums"][index]
        );
    }
    for (index, (row, number, half)) in halves.iter().enumerate() {
        let computed = reported["halves"][index].as_f64();
        assert_eq!(
            computed,
            Some(*half),
            "case {row:?}: expected the module's own half of {number} to be {half}, got {:?}",
            reported["halves"][index]
        );
    }
    // The `i64` the second module returns, which the specification hands JavaScript as a
    // `bigint`.
    assert_eq!(
        (
            reported["answer"].as_str(),
            reported["answerIsBigInt"].as_bool()
        ),
        (Some("42"), Some(true)),
        "expected the module's own i64 constant as a bigint, got {reported:?}"
    );
    // What the module DECLARES, which is what the two reflection calls report: its one
    // export, and no import at all.
    assert_eq!(
        reported["declaredExports"],
        json!([{ "name": "add", "kind": "function" }]),
        "expected the module's own export to be reported, got {:?}",
        reported["declaredExports"]
    );
    assert_eq!(
        reported["declaredImports"],
        json!([]),
        "expected no declared import, got {:?}",
        reported["declaredImports"]
    );
    assert_eq!(
        (
            reported["isModule"].as_bool(),
            reported["isInstance"].as_bool()
        ),
        (Some(true), Some(true)),
        "expected the compiled module and the instance to be of their own classes, got \
         {reported:?}"
    );
    // The validator answers for the module and against every buffer that is not one.
    for (row, valid) in [
        ("the module itself", true),
        ("a bad magic word", false),
        ("a truncated header", false),
    ] {
        assert_eq!(
            reported["validated"][row].as_bool(),
            Some(valid),
            "case {row:?}: expected validate to answer {valid}, got {:?}",
            reported["validated"][row]
        );
    }
    // Every buffer that is no module is refused as a COMPILE failure of its own class, and the
    // clause names the call that refused the bytes.
    for row in [
        "a bad magic word",
        "a truncated header",
        "an unknown version",
        "no bytes at all",
    ] {
        let refusal = &reported["refusals"][row];
        assert_eq!(
            (
                refusal["name"].as_str(),
                refusal["isError"].as_bool(),
                refusal["isCompileError"].as_bool(),
            ),
            (Some("CompileError"), Some(true), Some(true)),
            "case {row:?}: expected a CompileError that is an Error, got {refusal:?}"
        );
        assert!(
            refusal["message"]
                .as_str()
                .is_some_and(|worded| worded.starts_with("WebAssembly.compile(): ")
                    && worded.len() > "WebAssembly.compile(): ".len()),
            "case {row:?}: expected the clause to name the call that refused the bytes and \
             say what is wrong, got {refusal:?}"
        );
    }
    // The HEADER is the one part of the format whose failure is worded from the bytes
    // themselves: what was expected, what was found in its place, and where.
    for (row, clause) in [
        (
            "a bad magic word",
            "expected magic word 00 61 73 6d, found 00 00 00 00 @+0",
        ),
        (
            "an unknown version",
            "expected version 01 00 00 00, found 09 00 00 00 @+4",
        ),
    ] {
        let worded = reported["refusals"][row]["message"].as_str();
        let expected = format!("WebAssembly.compile(): {clause}");
        assert_eq!(
            worded,
            Some(expected.as_str()),
            "case {row:?}: expected {expected:?}, got {worded:?}"
        );
    }
}

/// RULE: guest WebAssembly runs under the interpreter's own bounds, so a module that would
/// run forever is STOPPED and the handler is answered with the trap — which, left unhandled,
/// is the function error the invocation reports.
///
/// The rows are the two ways a module does not stop on its own: a loop that never ends, which
/// the step budget stops, and a function that calls itself without end, which the
/// interpreter's own stack stops.
#[tokio::test]
async fn a_module_that_would_not_stop_is_stopped_and_the_handler_is_told() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let case = "a handler whose WebAssembly module does not stop";
    let router = emulator();
    let role = given_role(&router, case, "node-wasm-bounds-role", None).await;
    let function = "node-wasm-bounds-handler";
    given_function(
        &router,
        case,
        function,
        &role,
        "index.handler",
        &[("index.js", WASM_BOUNDS_HANDLER)],
    )
    .await;

    let reported = invoked(&router, case, function, &json!({})).await;
    for row in ["a loop that never ends", "endless recursion"] {
        let stopped = &reported[row];
        assert_eq!(
            (
                stopped["name"].as_str(),
                stopped["isRuntimeError"].as_bool()
            ),
            (Some("RuntimeError"), Some(true)),
            "case {row:?}: expected the interpreter to stop the call and the handler to be \
             told, got {stopped:?}"
        );
        assert!(
            stopped["message"].as_str().is_some_and(|worded| !worded.is_empty()),
            "case {row:?}: expected the interpreter's own account of the trap, got {stopped:?}"
        );
    }
}

/// RULE: `node:module` resolves, and the `require` its `createRequire` builds resolves the
/// node builtins and the handler's own files — while a module that is nowhere fails with the
/// module-not-found error naming THAT module, not the builtin the require was built from.
#[tokio::test]
async fn an_es_module_handler_builds_its_own_require_from_node_module() {
    let _stream = crate::invoke_request_id::one_invocation_stream_at_a_time().await;
    let case = "an ESM handler building its own require";
    let router = emulator();
    let role = given_role(&router, case, "node-create-require-role", None).await;
    let function = "node-create-require-handler";
    given_function(
        &router,
        case,
        function,
        &role,
        "index.handler",
        &[("index.mjs", CREATE_REQUIRE_HANDLER), ("helper.js", HELPER)],
    )
    .await;

    let reported = invoked(&router, case, function, &json!({})).await;

    // The require it built resolves a bare builtin, a `node:`-spelled one and the handler's
    // own sibling file, and each answers what that module computes.
    assert_eq!(
        reported["joined"].as_str(),
        Some("answers/two.json"),
        "expected the builtin's own path algebra, got {:?}",
        reported["joined"]
    );
    assert_eq!(
        reported["eolIsString"].as_bool(),
        Some(true),
        "expected the `node:`-spelled builtin to resolve, got {:?}",
        reported["eolIsString"]
    );
    assert_eq!(
        (reported["ownModule"].as_i64(), reported["fromPath"].as_i64()),
        (Some(42), Some(8)),
        "expected the handler's own module to be required through both forms of the \
         filename, got {reported:?}"
    );
    assert_eq!(
        reported["requireIsFunction"].as_bool(),
        Some(true),
        "expected createRequire to answer a require function, got {reported:?}"
    );
    // A module that is nowhere names ITSELF in the failure, under the class node states for a
    // require that resolved nothing.
    for (row, specifier) in [
        ("the handler's own missing file", "./nowhere.js"),
        ("a package that is not deployed", "left-pad"),
    ] {
        let member = if specifier.starts_with('.') {
            "missingLocal"
        } else {
            "missingPackage"
        };
        assert_eq!(
            (
                reported[member]["message"].as_str(),
                reported[member]["code"].as_str(),
            ),
            (
                Some(format!("Cannot find module '{specifier}'").as_str()),
                Some("MODULE_NOT_FOUND"),
            ),
            "case {row:?}: expected the failure to name {specifier:?}, got {:?}",
            reported[member]
        );
    }
    // What the module itself answers about the runtime's builtins.
    for (row, builtin) in [("path", true), ("node:path", true), ("left-pad", false)] {
        assert_eq!(
            reported["isBuiltin"][row].as_bool(),
            Some(builtin),
            "case {row:?}: expected isBuiltin to answer {builtin}, got {:?}",
            reported["isBuiltin"][row]
        );
    }
    assert_eq!(
        reported["builtinsCarryPath"].as_bool(),
        Some(true),
        "expected the reported builtins to carry a module this runtime supplies, got {:?}",
        reported["builtinsCarryPath"]
    );
    // "Must be a file URL object, file URL string, or absolute path string": a relative one
    // is the one filename `createRequire` refuses.
    assert_eq!(
        reported["refusedFilename"].as_str(),
        Some("ERR_INVALID_ARG_VALUE"),
        "expected a relative filename to be refused, got {:?}",
        reported["refusedFilename"]
    );
}
