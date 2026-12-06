// SPDX-License-Identifier: CC0-1.0

//! The REQUEST-SCOPED CONTEXT a managed Node.js handler keeps across its asynchronous work:
//! `AsyncLocalStorage.run(store, fn)` and the store `getStore()` answers from inside the work
//! `fn` started.
//!
//! RULE pinned here: the store belongs to the asynchronous WORK a call started, not to that
//! call's synchronous extent — so the continuation of a call after an `await`, a callback it
//! registered with `.then`, and a callback it scheduled on a timer all read back the store the
//! call was entered with; contexts whose work runs concurrently each read their own; a nested
//! `run` is read inside and the outer store again outside it; and a call made under no store
//! at all reads `undefined`. This is Node's own async-context propagation, which the whole
//! family of context-carrying libraries (tracing, request ids, scoped loggers) is built on.
//!
//! The rows differ along what the rule generalises over: how the work was started (an `await`,
//! a chained `.then`, a timer, a promise resolved later), how deep the call chain under the
//! context runs, how many contexts are in flight at once, whether the stores are held in one
//! storage or in two, and whether the reading call is inside a context at all.
//!
//! Every row RETURNS the store it read, so what is asserted is a store that really survived
//! rather than a value echoed from the event.

use std::io::Write as _;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// Where `CreateFunction` is bound.
const FUNCTIONS_URI: &str = "/2015-03-31/functions";

/// A well-formed execution role ARN, satisfying the model's `RoleArn` pattern.
const ROLE: &str = "arn:aws:iam::000000000000:role/service-role/lambda-exec";

/// The `Runtime` this function carries: the newest Node.js runtime the model declares a value
/// for (`smithy_query(query="shape", shape="Runtime")`).
const RUNTIME: &str = "nodejs24.x";

/// The function every row of the table runs in.
const FUNCTION: &str = "async-local-storage-context";

/// Lambda alone: nothing here reaches another service.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_lambda_awsgirapiservice::EmulatedService::new(Arc::clone(&engine)),
    );
    router
}

/// A SigV4 `Authorization` whose credential scope names Lambda, which is what routes the
/// request. The signature is never checked here.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=emulator-test-key/20260101/{REGION}/lambda/aws4_request, \
         SignedHeaders=host, Signature=not-verified"
    )
}

/// One Lambda `restJson1` call, as its status, headers and parsed body.
async fn lambda(
    router: &MultiServiceRouter,
    method: &str,
    uri: &str,
    body: &[u8],
) -> (u16, http::HeaderMap, Value) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("host", format!("lambda.{REGION}.amazonaws.com"))
        .header("authorization", authorization())
        .header("content-type", "application/json")
        .body(bytes::Bytes::from(body.to_vec()))
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let (parts, body) = response.into_parts();
    let parsed: Value = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&body).to_string()))
    };
    (parts.status.as_u16(), parts.headers, parsed)
}

/// How long this suite waits for the function to become `Active`: the transition is owed by
/// the CLOCK, so the wait is for that CONDITION and the deadline is generous.
const ACTIVE_BUDGET: Duration = Duration::from_secs(60);

/// How often the wait above looks again.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// Wait until `name` reports `State` `Active`, which is when an invocation reaches it.
async fn await_active(router: &MultiServiceRouter, name: &str) {
    let deadline = std::time::Instant::now() + ACTIVE_BUDGET;
    loop {
        let (_status, _headers, read) = lambda(
            router,
            "GET",
            &format!("{FUNCTIONS_URI}/{name}/configuration"),
            &[],
        )
        .await;
        if read["State"].as_str() == Some("Active") {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the function {name:?} never became Active within {ACTIVE_BUDGET:?}, got {read}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// A .zip deployment package holding `source` as `index.mjs`, and nothing else.
fn package(source: &str) -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    {
        let mut writer = zip::ZipWriter::new(&mut buffer);
        let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default();
        writer
            .start_file("index.mjs", options)
            .expect("the entry starts");
        writer
            .write_all(source.as_bytes())
            .expect("the entry's bytes");
        writer.finish().expect("a finished archive");
    }
    buffer.into_inner()
}

/// The handler: it enters stores through `AsyncLocalStorage` exactly as a context-carrying
/// library does, and answers what each probe read back — so one run answers the whole table.
const HANDLER: &str = r#"
import { AsyncLocalStorage } from "node:async_hooks";

const als = new AsyncLocalStorage();
const other = new AsyncLocalStorage();

// One turn of the event loop, as a handler waits for anything at all.
const tick = (after) => new Promise((resolve) => setTimeout(resolve, after === undefined ? 1 : after));

// The id the store holds, read AFTER an await: the reading the whole rule is about.
const readBackAfterAwait = async () => {
    await tick();
    return als.getStore().id;
};

// The same reading, at the bottom of a chain of asynchronous calls.
const readBackDeeper = async (depth) => {
    await tick();
    if (depth > 0) {
        return readBackDeeper(depth - 1);
    }
    return als.getStore().id;
};

const PROBES = {
    // The recorded case: the store is read back after one await of work the call started.
    "one await inside the context": () => als.run({ id: "entered" }, readBackAfterAwait),

    // The same, several awaits deep and through calls of its own.
    "a chain of awaits under the context": () => als.run({ id: "deep" }, () => readBackDeeper(3)),

    // Contexts whose work is interleaved: each reads back ITS OWN store, which is what makes
    // the context the work's rather than the engine's.
    "contexts running concurrently": async () => {
        const ids = ["a", "b", "c", "d"];
        const read = await Promise.all(ids.map((id) => als.run({ id }, readBackAfterAwait)));
        return read.join(",");
    },

    // A callback registered with `.then` inside the context runs under it too.
    "a then callback registered inside the context": () => als.run({ id: "chained" }, () => {
        return tick().then(() => als.getStore().id);
    }),

    // So does a callback the context scheduled on a timer.
    "a timer scheduled inside the context": () => als.run({ id: "timed" }, () => {
        return new Promise((resolve) => {
            setTimeout(() => resolve(als.getStore().id), 1);
        });
    }),

    // A promise the context creates and something else resolves later still carries it.
    "a promise resolved after the call returned": () => {
        let settle;
        const held = new Promise((resolve) => { settle = resolve; });
        const read = als.run({ id: "deferred" }, () => held.then(() => als.getStore().id));
        setTimeout(() => settle("now"), 1);
        return read;
    },

    // A nested `run` is read inside, and the outer store again after it — across an await on
    // both sides.
    "a nested run inside an outer one": () => als.run({ id: "outer" }, async () => {
        await tick();
        const inner = await als.run({ id: "inner" }, readBackAfterAwait);
        await tick();
        return inner + "/" + als.getStore().id;
    }),

    // Two storages hold two stores at once, and neither reads the other's.
    "two storages holding their own stores": () => als.run({ id: "first" }, () => {
        return other.run({ id: "second" }, async () => {
            await tick();
            return als.getStore().id + "/" + other.getStore().id;
        });
    }),

    // Outside every `run` there is no store: a reading made there answers `undefined`, before
    // and after work of a context has run.
    "a reading made under no context at all": async () => {
        const before = als.getStore();
        await als.run({ id: "transient" }, readBackAfterAwait);
        await tick();
        return String(before) + "/" + String(als.getStore());
    },

    // "Runs a function synchronously outside of a context": the store is set aside for the
    // extent of that call, and held again afterwards.
    "a call run outside the context it is inside": () => als.run({ id: "exited" }, async () => {
        const outside = await als.exit(async () => {
            await tick();
            return String(als.getStore());
        });
        return outside + "/" + als.getStore().id;
    }),

    // A callback BOUND to the context runs under it however much later it is called.
    "a callback bound to the context": () => {
        const bound = als.run({ id: "bound" }, () => AsyncLocalStorage.bind(() => als.getStore().id));
        return tick().then(() => bound());
    },
};

export const handler = async (event) => {
    const answers = {};
    for (const probe of event.probes) {
        try {
            answers[probe] = await PROBES[probe]();
        } catch (error) {
            answers[probe] = "raised: " + error.name + ": " + error.message;
        }
    }
    return answers;
};
"#;

/// The table the rule is asserted over: the probe the handler runs, and what it must read back.
const PROBES: &[(&str, &str)] = &[
    ("one await inside the context", "entered"),
    ("a chain of awaits under the context", "deep"),
    ("contexts running concurrently", "a,b,c,d"),
    ("a then callback registered inside the context", "chained"),
    ("a timer scheduled inside the context", "timed"),
    ("a promise resolved after the call returned", "deferred"),
    ("a nested run inside an outer one", "inner/outer"),
    ("two storages holding their own stores", "first/second"),
    ("a reading made under no context at all", "undefined/undefined"),
    ("a call run outside the context it is inside", "undefined/exited"),
    ("a callback bound to the context", "bound"),
];

/// RULE: the store a call is entered under is read back by the asynchronous work that call
/// started — after an await, in a chained callback, in a timer — and contexts whose work is
/// interleaved each read their own.
#[tokio::test]
async fn a_node_handlers_async_local_storage_survives_the_work_it_started() {
    let router = router();
    let (status, _headers, created) = lambda(
        &router,
        "POST",
        FUNCTIONS_URI,
        &serde_json::to_vec(&json!({
            "FunctionName": FUNCTION,
            "Role": ROLE,
            "Runtime": RUNTIME,
            "Handler": "index.handler",
            "Timeout": 60,
            "Code": {
                "ZipFile": base64::engine::general_purpose::STANDARD.encode(package(HANDLER)),
            },
        }))
        .expect("the create body serializes"),
    )
    .await;
    assert_eq!(
        status, 201,
        "expected HTTP 201 from CreateFunction, got {status} ({created})"
    );
    await_active(&router, FUNCTION).await;

    let event = json!({
        "probes": PROBES.iter().map(|(probe, _)| *probe).collect::<Vec<&str>>(),
    });
    let (status, headers, answers) = lambda(
        &router,
        "POST",
        &format!("{FUNCTIONS_URI}/{FUNCTION}/invocations"),
        event.to_string().as_bytes(),
    )
    .await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from Invoke, got {status} ({answers})"
    );
    assert!(
        headers.get("x-amz-function-error").is_none(),
        "expected the run to answer, got the function error {:?} with {answers}",
        headers.get("x-amz-function-error")
    );

    for (probe, expected) in PROBES {
        let held = answers[*probe].as_str();
        assert_eq!(
            held,
            Some(*expected),
            "case {probe:?}: expected the store the context was entered with ({expected:?}), \
             got {held:?}"
        );
    }
}
