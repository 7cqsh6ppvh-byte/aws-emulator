// SPDX-License-Identifier: CC0-1.0

//! The ENGINE a container's `node` program runs on, and the HTTP server that program
//! registers.
//!
//! # The rule this module implements
//!
//! A container's program is "the command that's passed to the container"
//! (`ContainerDefinition$command`), and a command naming a JavaScript runtime with a program to
//! run RUNS it: the container's whole behaviour — the server it starts, the port that server
//! listens on, the status and body it answers one request with — is whatever that code does. So
//! the code is EXECUTED, on the QuickJS engine embedded in this process (`rquickjs`), and never
//! guessed at from the text of the program: a path the program answers 200 for is one its own
//! handler ended a response on, and a path it answers nothing for is one its handler left
//! unanswered.
//!
//! # What the program can reach, and what it cannot
//!
//! The engine is plain QuickJS: it has no filesystem, no process, no network and no module
//! loader of its own, and nothing here adds one. The host functions installed beside the
//! program are the only seams it has — the two console writers, the channel one response travels
//! back over, and the one a `listen` reports the port it bound on — and the prelude DELETES them
//! from the global object before any of the program's own code is compiled, so a program that
//! rebinds `globalThis` cannot reach them a second time.
//!
//! `require` answers the pure core modules this workspace keeps once
//! ([`::service_common::node_guest_modules::PURE_CORE_MODULES`] — the path algebra, the value
//! formatter, the event emitter and the URL and query codecs, none of which reaches anything of
//! the host), plus the `http` server object model, the `os` facts and the `process` of THIS
//! module, whose `env` is the container's own environment and nothing of the process this
//! emulator runs in. Every other name throws the way a module that is not installed does: there
//! is no `fs`, `net`, `child_process`, `worker_threads` or `vm`.
//!
//! That split is the one that shared module states: what is the same for every service running
//! such a program — Node's pure standard library — is compiled from there rather than copied
//! here, and what stays in the service crate is what is genuinely the service's — the engine and
//! its ceilings, the host functions one run reaches, the environment its `process` publishes, and
//! the protocol it is handed its work over, which for a container is one HTTP request to the
//! server its program registered.
//!
//! # Bounds
//!
//! Every bound lives in host code the program cannot reach, and each is spent per RUN — the
//! start of the program, and each request it is handed afterwards:
//!
//! * a WALL CLOCK ([`RUN_WALL_CLOCK`]) and a budget of ENGINE CHECKS ([`RUN_ENGINE_CHECKS`]),
//!   both spent by the engine's own interrupt handler as it works, so a program that loops
//!   without exit is stopped after the same amount of work on every host;
//! * a HEAP ([`RUN_MEMORY_BYTES`]) and a JavaScript STACK ([`RUN_STACK_BYTES`]), both the
//!   engine's own, so deep recursion ends the run with the engine's own exception;
//! * a cap on the TIMER callbacks one run performs ([`MAX_TIMER_TICKS`]) — the timers run on a
//!   VIRTUAL clock, so nothing here ever sleeps, and a program that reschedules for ever is
//!   stopped by the count rather than by the wait;
//! * a cap on what one run reports back over its streams and its response body
//!   ([`MAX_CAPTURED_BYTES`]).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use ::rquickjs::function::Func;
use ::rquickjs::{CatchResultExt, Context, Ctx, Runtime, Value};

/// How long ONE run of a container's program may take before the engine's interrupt handler
/// stops it: starting the program, and answering one request afterwards.
///
/// An EMULATOR bound, not an AWS one: the code runs in this process, so a loop with no exit
/// would otherwise hold a thread for ever. Long enough for a server's program to start and for
/// its handler to answer one request.
pub(super) const RUN_WALL_CLOCK: Duration = Duration::from_secs(2);

/// How many times the engine may ask whether to keep going before one run is stopped — the STEP
/// bound beside the wall-clock one, and the one that does not depend on how fast the host is.
const RUN_ENGINE_CHECKS: u64 = 2_000_000;

/// The heap one engine is built with.
const RUN_MEMORY_BYTES: usize = 64 * 1024 * 1024;

/// The JavaScript stack one engine is built with. Well inside the stack of the thread the engine
/// is on ([`super::node_program`]), so deep recursion in a program ends that run with the
/// engine's own stack-overflow exception rather than touching the thread's guard page.
const RUN_STACK_BYTES: usize = 512 * 1024;

/// The most bytes one run reports back over each of its two streams and over its response body.
/// Past it a stream keeps what it already captured and the rest is dropped, so a one-line
/// program cannot make an unbounded log or response.
const MAX_CAPTURED_BYTES: usize = 64 * 1024;

/// How many timer callbacks one run performs. The timers run on a virtual clock, so this bounds
/// a program that reschedules work for ever: past it the run stops performing callbacks and
/// answers with whatever it has.
const MAX_TIMER_TICKS: u32 = 10_000;

/// The media type a response's own header names, read back off the headers the program ended its
/// response with.
const CONTENT_TYPE_HEADER: &str = "content-type";

/// The statuses a response can carry: the informational, successful, redirection, client-error
/// and server-error classes, which is the whole of what an HTTP status line holds.
const RESPONSE_STATUSES: ::std::ops::RangeInclusive<u16> = 100..=599;

/// The ports something can listen on, as a port number is bounded on the wire — the range the
/// runtime itself holds a `listen` to.
const LISTENABLE_PORTS: ::std::ops::RangeInclusive<i64> = 1..=65_535;

/// What the server a container's program registered answered one request with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeAnswer {
    /// The status the program's handler ended the response with.
    pub status: u16,
    /// The media type its own `content-type` header named, where it named one.
    pub content_type: Option<String>,
    /// The bytes it wrote to the response.
    pub body: Vec<u8>,
}

/// What ONE run of a container's program produced.
#[derive(Debug, Clone, Default)]
pub struct NodeRun {
    /// Everything the run wrote to standard output, verbatim — the bytes the container's log
    /// driver delivers.
    pub stdout: String,
    /// Everything it wrote to standard error, verbatim.
    pub stderr: String,
    /// The response its handler ended, for a run that was handed a request and answered it.
    pub answer: Option<NodeAnswer>,
    /// The PORTS its servers reported binding while this run went on, in the order they bound:
    /// the ports the container is listening on from then on.
    pub listening: Vec<i32>,
    /// The uncaught exception that ended the run, if one did.
    pub failure: Option<String>,
}

/// What one run captured while it was going on.
#[derive(Debug, Default)]
struct Capture {
    stdout: String,
    stderr: String,
    answer: Option<NodeAnswer>,
    listening: Vec<i32>,
}

impl Capture {
    /// Append `text` to one of the streams, inside what is left of [`MAX_CAPTURED_BYTES`] for it
    /// and on a character boundary, so a capped stream is still a string.
    fn write(&mut self, error_stream: bool, text: &str) {
        let stream = if error_stream {
            &mut self.stderr
        } else {
            &mut self.stdout
        };
        let room = MAX_CAPTURED_BYTES.saturating_sub(stream.len());
        if room == 0 {
            return;
        }
        let mut end = text.len().min(room);
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        stream.push_str(&text[..end]);
    }
}

/// The guard over a capture, recovering a poisoned lock rather than panicking with it: the
/// capture is this run's own, so whatever a panic left in it is still the only output there is.
fn captured(capture: &Arc<Mutex<Capture>>) -> ::std::sync::MutexGuard<'_, Capture> {
    capture.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What ONE run may spend: the asks the engine has already made of its interrupt handler, and
/// the instant that run is stopped at.
#[derive(Debug)]
struct Spending {
    checks: u64,
    deadline: Instant,
}

impl Spending {
    /// A fresh budget: no check spent, and the wall clock one run is allowed.
    fn fresh() -> Self {
        Self {
            checks: 0,
            deadline: Instant::now() + RUN_WALL_CLOCK,
        }
    }
}

/// The PROCESS a container's `node` program is: the engine with that program already evaluated,
/// ready to answer a request with the server it registered.
///
/// Built ONCE and then handed request after request ([`super::node_program`]), because a
/// container runs its program as one process: the server its program started, and everything it
/// holds in memory, is there for the next request.
///
/// It is NOT `Send`: every object here belongs to the one engine and the one thread it was built
/// on, so the process is reached by handing a request to that thread.
pub(super) struct NodeProcess {
    /// The engine itself. Never read after the build: it is held because dropping it ends the
    /// process.
    _runtime: Runtime,
    /// The context the program was evaluated in, which is what a request is served by.
    context: Context,
    /// What the code running in it writes and answers, read off after each run.
    capture: Arc<Mutex<Capture>>,
    /// What the run IN FLIGHT may spend, reset before each one: the engine's interrupt handler
    /// is installed once with the process and reads this.
    spending: Arc<Mutex<Spending>>,
}

impl NodeProcess {
    /// START the process: build the engine under every bound this module declares, install the
    /// host surface and the runtime prelude over it, and evaluate `source` — the program the
    /// container's command named — with `environment` as its process environment and `argv` as
    /// its command line.
    ///
    /// What the program wrote while starting, the ports its servers bound and the account of a
    /// start that raised are what this answers beside the process itself. `None` for an engine
    /// that could not be stood up at all.
    pub(super) fn start(
        source: &str,
        environment: &BTreeMap<String, String>,
        argv: &[String],
    ) -> Option<(Self, NodeRun)> {
        let capture = Arc::new(Mutex::new(Capture::default()));
        let spending = Arc::new(Mutex::new(Spending::fresh()));
        let runtime = Runtime::new().ok()?;
        runtime.set_memory_limit(RUN_MEMORY_BYTES);
        runtime.set_max_stack_size(RUN_STACK_BYTES);
        // The only thing that can stop code with no exit: a deadline cannot preempt a loop
        // running on this thread, but the engine ASKS this handler as it works — so the handler
        // counts the asks (the step bound) and checks the clock, both of them the RUN's own
        // ([`Spending`]) rather than the process's, so a process that has served many requests
        // is not stopped for what the earlier ones spent.
        let spent = Arc::clone(&spending);
        runtime.set_interrupt_handler(Some(Box::new(move || {
            let mut spending = spent.lock().unwrap_or_else(PoisonError::into_inner);
            spending.checks = spending.checks.saturating_add(1);
            spending.checks > RUN_ENGINE_CHECKS || Instant::now() >= spending.deadline
        })));
        let context = Context::full(&runtime).ok()?;
        let process = Self {
            _runtime: runtime,
            context,
            capture,
            spending,
        };
        let started = process.run(|ctx| {
            install_host_functions(ctx, &process.capture)?;
            set_json(ctx, "__ecsNodeCore", &core_module_sources())?;
            set_json(ctx, "__ecsNodeEnv", &environment_object(environment))?;
            set_json(ctx, "__ecsNodeArgv", &argv_array(argv))?;
            run_one(ctx, &runtime_prelude())?;
            // The container's own program. Whatever it logs while starting is what its log
            // carries, whatever server it starts is what answers every request below, and
            // whatever work it scheduled is performed before the start is reported.
            run_one(ctx, source)?;
            run_one(ctx, DRAIN_SCRIPT)
        });
        Some((process, started))
    }

    /// Hand one request for `path` with `method`, addressed to `port`, to the server this
    /// process's program registered THERE, and answer what it answered and wrote while answering
    /// it.
    ///
    /// A program listening on several ports has one server per port, so the port the request was
    /// addressed to is what decides which of them answers; a port no server of the program is
    /// listening on is answered by nothing.
    pub(super) fn serve(&self, port: i32, method: &str, path: &str) -> NodeRun {
        self.run(|ctx| {
            set_json(ctx, "__ecsNodeRequest", &request_object(port, method, path))?;
            run_one(ctx, DISPATCH_SCRIPT)?;
            run_one(ctx, DRAIN_SCRIPT)
        })
    }

    /// Perform one run of this process's code: a fresh budget, a fresh capture, and what the run
    /// left in that capture.
    fn run<R>(&self, run: R) -> NodeRun
    where
        R: FnOnce(&Ctx<'_>) -> Result<(), String>,
    {
        *self
            .spending
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Spending::fresh();
        // The capture is the RUN's: what the program wrote for an earlier request was reported
        // with that request.
        *captured(&self.capture) = Capture::default();
        let failure = self.context.with(|ctx| run(&ctx)).err();
        let captured = captured(&self.capture);
        NodeRun {
            stdout: captured.stdout.clone(),
            stderr: captured.stderr.clone(),
            answer: captured.answer.clone(),
            listening: captured.listening.clone(),
            failure,
        }
    }
}

/// Evaluate one script in `ctx`, turning an uncaught exception into the text the run reports as
/// its failure.
fn run_one(ctx: &Ctx<'_>, script: &str) -> Result<(), String> {
    ctx.eval::<Value<'_>, _>(script)
        .catch(ctx)
        .map(|_| ())
        .map_err(|caught| caught.to_string())
}

/// Define the global `name` as the value `json` parses to, so a value this emulator hands the
/// program is built by the engine's own `JSON.parse` rather than assembled through the host
/// binding layer.
fn set_json(ctx: &Ctx<'_>, name: &str, json: &str) -> Result<(), String> {
    let script = format!("globalThis.{name} = JSON.parse({});", json_literal(json));
    run_one(ctx, &script)
}

/// `json` as a JavaScript string literal, which is what [`set_json`] parses: JSON is itself
/// valid JSON, so the text is encoded once more by the one encoder this crate already has.
fn json_literal(json: &str) -> String {
    ::serde_json::Value::String(json.to_string()).to_string()
}

/// The pure core modules the program's `require` answers with, as the JSON the prelude compiles
/// them from — the ONE copy of them this workspace keeps
/// ([`::service_common::node_guest_modules`]).
fn core_module_sources() -> String {
    let map: ::serde_json::Map<String, ::serde_json::Value> =
        ::service_common::node_guest_modules::PURE_CORE_MODULES
            .iter()
            .map(|(name, source)| {
                (
                    (*name).to_string(),
                    ::serde_json::Value::String((*source).to_string()),
                )
            })
            .collect();
    ::serde_json::Value::Object(map).to_string()
}

/// The container's environment, as the JSON `process.env` is parsed from.
fn environment_object(environment: &BTreeMap<String, String>) -> String {
    let map: ::serde_json::Map<String, ::serde_json::Value> = environment
        .iter()
        .map(|(name, value)| (name.clone(), ::serde_json::Value::String(value.clone())))
        .collect();
    ::serde_json::Value::Object(map).to_string()
}

/// The command line, as the JSON `process.argv` is parsed from.
fn argv_array(argv: &[String]) -> String {
    ::serde_json::Value::Array(
        argv.iter()
            .map(|word| ::serde_json::Value::String(word.clone()))
            .collect(),
    )
    .to_string()
}

/// One request, as the JSON the `req` object handed to the program is parsed from, beside the
/// PORT it was addressed to — which is what decides which of the program's servers answers it.
fn request_object(port: i32, method: &str, path: &str) -> String {
    ::serde_json::json!({ "port": port, "method": method, "url": path }).to_string()
}

/// Install the four host functions the program reaches this emulator through: the two console
/// writers, the channel a response travels back over, and the one a `listen` reports its port
/// on.
///
/// These are the ONLY host functions the program can reach, and the prelude deletes every one of
/// them from the global object before the program's own code is compiled (see this module's
/// header).
fn install_host_functions(ctx: &Ctx<'_>, capture: &Arc<Mutex<Capture>>) -> Result<(), String> {
    let to_stdout = Arc::clone(capture);
    ctx.globals()
        .set(
            "__ecsNodeStdout",
            Func::from(move |text: String| captured(&to_stdout).write(false, &text)),
        )
        .map_err(|error| format!("the console could not be installed: {error}"))?;
    let to_stderr = Arc::clone(capture);
    ctx.globals()
        .set(
            "__ecsNodeStderr",
            Func::from(move |text: String| captured(&to_stderr).write(true, &text)),
        )
        .map_err(|error| format!("the console could not be installed: {error}"))?;
    let bound = Arc::clone(capture);
    ctx.globals()
        .set(
            "__ecsNodeListen",
            Func::from(move |port: i32| {
                // Mirrored here as well as in the prelude: what the host records as a port the
                // container is reachable on is a port something can listen on, whatever the
                // program asked for.
                if !LISTENABLE_PORTS.contains(&i64::from(port)) {
                    return;
                }
                let mut capture = captured(&bound);
                if !capture.listening.contains(&port) {
                    capture.listening.push(port);
                }
            }),
        )
        .map_err(|error| format!("the listening channel could not be installed: {error}"))?;
    let answered = Arc::clone(capture);
    ctx.globals()
        .set(
            "__ecsNodeRespond",
            Func::from(move |status: i32, headers: String, body: String| {
                let mut capture = captured(&answered);
                if capture.answer.is_some() {
                    // The response is the FIRST one the handler ended: a second `end` on the
                    // same response changes nothing a client sees.
                    return;
                }
                // A status outside the ones a response can carry is no response: an HTTP
                // server rejects such a status line rather than sending a success, so the run
                // reports that the program answered nothing rather than a status it never
                // produced.
                let Some(status) = u16::try_from(status)
                    .ok()
                    .filter(|status| RESPONSE_STATUSES.contains(status))
                else {
                    return;
                };
                let mut end = MAX_CAPTURED_BYTES.min(body.len());
                while end > 0 && !body.is_char_boundary(end) {
                    end -= 1;
                }
                capture.answer = Some(NodeAnswer {
                    status,
                    content_type: response_content_type(&headers),
                    body: body.as_bytes()[..end].to_vec(),
                });
            }),
        )
        .map_err(|error| format!("the response channel could not be installed: {error}"))?;
    Ok(())
}

/// The media type the program's own response headers named, read back off the JSON object the
/// prelude collected them in — `None` for a response that named none.
fn response_content_type(json: &str) -> Option<String> {
    let ::serde_json::Value::Object(map) = ::serde_json::from_str::<::serde_json::Value>(json).ok()?
    else {
        return None;
    };
    map.into_iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(CONTENT_TYPE_HEADER))
        .and_then(|(_, value)| match value {
            ::serde_json::Value::String(text) => Some(text),
            ::serde_json::Value::Null => None,
            other => Some(other.to_string()),
        })
}

/// Perform the callbacks the program's own virtual clock has due, under the cap this module
/// declares — which is what makes a `listen` callback, a `process.nextTick` and a promise
/// continuation run before the run is reported.
const DRAIN_SCRIPT: &str = "globalThis.__ecsNodeDriver.drain();";

/// Hand the request in `__ecsNodeRequest` to the server the program registered.
const DISPATCH_SCRIPT: &str = "globalThis.__ecsNodeDriver.dispatch(globalThis.__ecsNodeRequest);";

/// The runtime a container's `node` program runs inside: the console it writes through, the
/// `process` it reads its environment from, the timers it schedules work on, and the `http`
/// module its server is registered with.
///
/// Written in JavaScript over the host functions installed beside it, so what the program
/// observes is the engine's own semantics. It captures those functions and the engine builtins
/// it needs and then DELETES them from the global object, so a program that rebinds `JSON` or
/// `globalThis` cannot change how its own response is rendered or reach a host function again.
const RUNTIME_PRELUDE: &str = r##"
(function () {
    var hostStdout = globalThis.__ecsNodeStdout;
    var hostStderr = globalThis.__ecsNodeStderr;
    var hostRespond = globalThis.__ecsNodeRespond;
    var hostListen = globalThis.__ecsNodeListen;
    var coreSources = globalThis.__ecsNodeCore || {};
    var environment = globalThis.__ecsNodeEnv || {};
    var argv = globalThis.__ecsNodeArgv || [];
    delete globalThis.__ecsNodeStdout;
    delete globalThis.__ecsNodeStderr;
    delete globalThis.__ecsNodeRespond;
    delete globalThis.__ecsNodeListen;
    delete globalThis.__ecsNodeCore;
    delete globalThis.__ecsNodeEnv;
    delete globalThis.__ecsNodeArgv;

    var stringify = JSON.stringify;
    var maxTicks = __ECS_MAX_TIMER_TICKS__;
    var lowestPort = __ECS_LOWEST_PORT__;
    var highestPort = __ECS_HIGHEST_PORT__;

    function toText(value) {
        if (value === undefined || value === null) { return ""; }
        if (typeof value === "string") { return value; }
        return String(value);
    }

    /* ---- the core modules, compiled once each from the shared sources ---- */
    var core = {};
    function moduleNotFound(request) {
        var missing = new Error("Cannot find module '" + toText(request) + "'");
        missing.code = "MODULE_NOT_FOUND";
        return missing;
    }
    function coreRequire(request) {
        var name = toText(request).replace(/^node:/, "");
        if (Object.prototype.hasOwnProperty.call(core, name)) { return core[name]; }
        if (Object.prototype.hasOwnProperty.call(coreSources, name)) {
            return loadCore(name, coreSources[name]);
        }
        throw moduleNotFound(request);
    }
    function loadCore(name, source) {
        var held = { exports: {} };
        /* Cached before the body runs, as a module system does, so two modules that require
           each other see a partial export rather than being compiled twice. */
        core[name] = held.exports;
        var compiled = new Function(
            "exports", "require", "module", "__filename", "__dirname", source
        );
        compiled.call(held.exports, held.exports, coreRequire, held,
                      "/usr/local/lib/node/" + name + ".js", "/usr/local/lib/node");
        core[name] = held.exports;
        return core[name];
    }
    Object.keys(coreSources).forEach(function (name) {
        if (!Object.prototype.hasOwnProperty.call(core, name)) {
            loadCore(name, coreSources[name]);
        }
    });
    var EventEmitter = core.events;
    var util = core.util;

    /* ---- the program's clock: timers on a VIRTUAL clock, so nothing ever sleeps ---- */
    var clock = 0;
    var timers = [];
    var sequence = 0;
    function schedule(fn, delay, args, every) {
        if (typeof fn !== "function") { return null; }
        var wait = Number(delay);
        if (!(wait >= 0)) { wait = 0; }
        sequence += 1;
        var timer = { fn: fn, due: clock + wait, every: every ? wait : null,
                      args: args || [], live: true, order: sequence };
        timers.push(timer);
        return timer;
    }
    function clearTimer(timer) {
        if (timer && typeof timer === "object") { timer.live = false; }
    }
    function tick() {
        var earliest = null;
        for (var i = 0; i < timers.length; i++) {
            var timer = timers[i];
            if (!timer.live) { continue; }
            if (earliest === null || timer.due < earliest.due ||
                (timer.due === earliest.due && timer.order < earliest.order)) { earliest = timer; }
        }
        timers = timers.filter(function (held) { return held.live; });
        if (earliest === null) { return false; }
        if (earliest.due > clock) { clock = earliest.due; }
        if (earliest.every === null) { earliest.live = false; }
        else { earliest.due = clock + (earliest.every > 1 ? earliest.every : 1); }
        try { earliest.fn.apply(null, earliest.args); }
        catch (error) { hostStderr("Uncaught " + util.inspect(error) + "\n"); }
        return true;
    }
    /* Every callback the clock has due, under the host's cap: a program that reschedules for
       ever is stopped by the count rather than by a wait. */
    function drain() {
        var ran = 0;
        while (ran < maxTicks && tick()) { ran += 1; }
        return ran;
    }

    /* ---- the console: every line goes to the stream the program wrote it on, formatted the
       way Node formats one (the shared `util`) ---- */
    function out() { hostStdout(util.format.apply(null, arguments) + "\n"); }
    function err() { hostStderr(util.format.apply(null, arguments) + "\n"); }

    /* ---- http: the server the program registers, and the request it is handed ---- */
    var STATUS_CODES = {
        200: "OK", 201: "Created", 202: "Accepted", 204: "No Content", 301: "Moved Permanently",
        302: "Found", 303: "See Other", 304: "Not Modified", 307: "Temporary Redirect",
        308: "Permanent Redirect", 400: "Bad Request", 401: "Unauthorized", 403: "Forbidden",
        404: "Not Found", 405: "Method Not Allowed", 409: "Conflict", 410: "Gone",
        413: "Payload Too Large", 415: "Unsupported Media Type", 422: "Unprocessable Entity",
        429: "Too Many Requests", 500: "Internal Server Error", 501: "Not Implemented",
        502: "Bad Gateway", 503: "Service Unavailable", 504: "Gateway Timeout"
    };
    var servers = [];
    function ServerResponse() {
        EventEmitter.call(this);
        this.statusCode = 200;
        this.statusMessage = null;
        this.headersSent = false;
        this.finished = false;
        this.writableEnded = false;
        this._headers = {};
        this._chunks = [];
    }
    ServerResponse.prototype = Object.create(EventEmitter.prototype);
    ServerResponse.prototype.constructor = ServerResponse;
    ServerResponse.prototype.setHeader = function (name, value) {
        this._headers[toText(name).toLowerCase()] =
            Array.isArray(value) ? value.map(toText).join(", ") : toText(value);
        return this;
    };
    ServerResponse.prototype.getHeader = function (name) {
        return this._headers[toText(name).toLowerCase()];
    };
    ServerResponse.prototype.getHeaders = function () {
        var held = {};
        var self = this;
        Object.keys(self._headers).forEach(function (name) { held[name] = self._headers[name]; });
        return held;
    };
    ServerResponse.prototype.hasHeader = function (name) {
        return this.getHeader(name) !== undefined;
    };
    ServerResponse.prototype.removeHeader = function (name) {
        delete this._headers[toText(name).toLowerCase()];
        return this;
    };
    ServerResponse.prototype.writeHead = function (status, reason, headers) {
        this.statusCode = Number(status) || 200;
        var given = headers;
        if (reason && typeof reason === "object") { given = reason; }
        else if (typeof reason === "string") { this.statusMessage = reason; }
        if (given) {
            var self = this;
            Object.keys(given).forEach(function (name) { self.setHeader(name, given[name]); });
        }
        this.headersSent = true;
        return this;
    };
    ServerResponse.prototype.flushHeaders = function () { this.headersSent = true; return this; };
    ServerResponse.prototype.setTimeout = function () { return this; };
    ServerResponse.prototype.write = function (chunk, encoding, done) {
        if (chunk !== undefined && chunk !== null) { this._chunks.push(toText(chunk)); }
        if (typeof encoding === "function") { schedule(encoding, 0, [], false); }
        else if (typeof done === "function") { schedule(done, 0, [], false); }
        return true;
    };
    ServerResponse.prototype.end = function (chunk, encoding, done) {
        if (this.finished) { return this; }
        if (typeof chunk === "function") { done = chunk; chunk = undefined; }
        else if (typeof encoding === "function") { done = encoding; }
        if (chunk !== undefined && chunk !== null) { this.write(chunk); }
        this.finished = true;
        this.writableEnded = true;
        this.headersSent = true;
        hostRespond(this.statusCode, stringify(this._headers), this._chunks.join(""));
        if (typeof done === "function") { schedule(done, 0, [], false); }
        this.emit("finish");
        this.emit("close");
        return this;
    };
    function IncomingMessage(method, url) {
        EventEmitter.call(this);
        this.method = method;
        this.url = url;
        this.httpVersion = "1.1";
        this.httpVersionMajor = 1;
        this.httpVersionMinor = 1;
        /* The seam one request arrives over carries its method and its path, so the program is
           handed those and no header it was not sent. */
        this.headers = {};
        this.rawHeaders = [];
        this.complete = false;
        this.socket = { remoteAddress: null, localAddress: null, remotePort: null };
        this.connection = this.socket;
    }
    IncomingMessage.prototype = Object.create(EventEmitter.prototype);
    IncomingMessage.prototype.constructor = IncomingMessage;
    IncomingMessage.prototype.setEncoding = function () { return this; };
    IncomingMessage.prototype.resume = function () { return this; };
    IncomingMessage.prototype.pause = function () { return this; };
    IncomingMessage.prototype.setTimeout = function () { return this; };

    function Server(handler) {
        EventEmitter.call(this);
        this.listening = false;
        this._port = null;
        if (typeof handler === "function") { this.on("request", handler); }
        servers.push(this);
    }
    Server.prototype = Object.create(EventEmitter.prototype);
    Server.prototype.constructor = Server;
    Server.prototype.listen = function () {
        var self = this;
        var callback = null;
        for (var i = 0; i < arguments.length; i++) {
            var given = arguments[i];
            if (typeof given === "function") { callback = given; }
            else if (typeof given === "number") { this._port = given; }
            else if (typeof given === "string" && /^[0-9]+$/.test(given)) {
                this._port = Number(given);
            } else if (typeof given === "object" && given && given.port !== undefined) {
                this._port = Number(given.port);
            }
        }
        /* A port outside the ones a port number holds is no port to listen on, which is what
           the runtime itself answers such a call with. */
        if (this._port !== null &&
            (!isFinite(this._port) || Math.floor(this._port) !== this._port ||
             this._port < lowestPort || this._port > highestPort)) {
            var refused = new RangeError(
                "options.port should be >= " + lowestPort + " and <= " + highestPort +
                ". Received " + this._port + "."
            );
            refused.code = "ERR_SOCKET_BAD_PORT";
            this._port = null;
            throw refused;
        }
        this.listening = true;
        /* The port the server BOUND, reported to the host: that is where the workload behind
           this container is reached from then on. */
        if (this._port !== null) {
            hostListen(this._port);
        }
        schedule(function () {
            self.emit("listening");
            if (callback) { callback(); }
        }, 0, [], false);
        return this;
    };
    Server.prototype.address = function () {
        return this.listening ? { address: "0.0.0.0", family: "IPv4", port: this._port } : null;
    };
    Server.prototype.close = function (callback) {
        this.listening = false;
        if (typeof callback === "function") { schedule(callback, 0, [], false); }
        return this;
    };
    Server.prototype.setTimeout = function () { return this; };
    Server.prototype.unref = function () { return this; };
    Server.prototype.ref = function () { return this; };

    function createServer(options, handler) {
        return new Server(typeof options === "function" ? options : handler);
    }
    core.http = {
        createServer: createServer,
        Server: Server,
        ServerResponse: ServerResponse,
        IncomingMessage: IncomingMessage,
        STATUS_CODES: STATUS_CODES,
        METHODS: ["DELETE", "GET", "HEAD", "OPTIONS", "PATCH", "POST", "PUT"]
    };

    /* ---- the process this program runs as: the container's own environment, and nothing of
       the process this emulator runs in ---- */
    var processObject = {
        env: environment,
        argv: argv,
        argv0: "node",
        platform: "linux",
        arch: "x64",
        pid: 1,
        cwd: function () { return "/"; },
        uptime: function () { return clock / 1000; },
        hrtime: function () { return [Math.floor(clock / 1000), (clock % 1000) * 1000000]; },
        memoryUsage: function () {
            return { rss: 0, heapTotal: 0, heapUsed: 0, external: 0 };
        },
        nextTick: function (fn) {
            schedule(fn, 0, Array.prototype.slice.call(arguments, 1), false);
        },
        on: function () { return this; },
        once: function () { return this; },
        off: function () { return this; },
        removeListener: function () { return this; },
        emitWarning: function (warning) { hostStderr("Warning: " + util.inspect(warning) + "\n"); },
        exitCode: 0,
        stdout: { write: function (chunk) { hostStdout(toText(chunk)); return true; } },
        stderr: { write: function (chunk) { hostStderr(toText(chunk)); return true; } }
    };
    core.process = processObject;
    core.os = {
        platform: function () { return "linux"; },
        arch: function () { return "x64"; },
        type: function () { return "Linux"; },
        tmpdir: function () { return "/tmp"; },
        cpus: function () { return []; },
        EOL: "\n"
    };

    globalThis.setTimeout = function (fn, delay) {
        return schedule(fn, delay, Array.prototype.slice.call(arguments, 2), false);
    };
    globalThis.setInterval = function (fn, delay) {
        return schedule(fn, delay, Array.prototype.slice.call(arguments, 2), true);
    };
    globalThis.setImmediate = function (fn) {
        return schedule(fn, 0, Array.prototype.slice.call(arguments, 1), false);
    };
    globalThis.clearTimeout = clearTimer;
    globalThis.clearInterval = clearTimer;
    globalThis.clearImmediate = clearTimer;
    globalThis.console = { log: out, info: out, debug: out, dir: out, group: out,
                           groupEnd: function () {}, warn: err, error: err, trace: err };
    globalThis.URL = core.url.URL;
    globalThis.URLSearchParams = core.url.URLSearchParams;
    globalThis.process = processObject;
    globalThis.require = coreRequire;
    globalThis.module = { exports: {} };
    globalThis.exports = globalThis.module.exports;

    /* The server a request is handed to: the last one the program registered that is listening
       on the PORT the request was addressed to, because that is the server the connection to
       that port reaches — a program listening on two ports answers each with its own handler. */
    function listeningOn(port) {
        for (var i = servers.length - 1; i >= 0; i--) {
            if (servers[i].listening && servers[i]._port === port) { return servers[i]; }
        }
        return null;
    }

    globalThis.__ecsNodeDriver = {
        drain: drain,
        /* Hand one request to that server. `false` says the program is listening on nothing at
           the port it was addressed to, which is a request nothing inside the container
           answers. */
        dispatch: function (incoming) {
            var serving = listeningOn(incoming.port);
            if (serving === null) { return false; }
            var request = new IncomingMessage(incoming.method, incoming.url);
            var response = new ServerResponse();
            schedule(function () {
                request.complete = true;
                request.emit("end");
            }, 0, [], false);
            serving.emit("request", request, response);
            return true;
        }
    };
})();
"##;

/// [`RUNTIME_PRELUDE`] with the host's own caps written into it, which is what the engine
/// evaluates: the cap lives in host code the program cannot reach, and reaches the prelude as a
/// literal rather than as a global a program could rebind.
fn runtime_prelude() -> String {
    RUNTIME_PRELUDE
        .replace("__ECS_MAX_TIMER_TICKS__", &MAX_TIMER_TICKS.to_string())
        .replace("__ECS_LOWEST_PORT__", &LISTENABLE_PORTS.start().to_string())
        .replace("__ECS_HIGHEST_PORT__", &LISTENABLE_PORTS.end().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One program of the rows below, started with no environment of its own.
    fn started(source: &str) -> (NodeProcess, NodeRun) {
        NodeProcess::start(source, &BTreeMap::new(), &[])
            .expect("the engine stands up in this process")
    }

    /// RULE: a container's program RUNS — the server it registers answers each request
    /// addressed to the port it bound with the status, media type and body its own handler
    /// produced, and a request its handler answers nothing for is answered by nothing.
    ///
    /// The rows span what the rule generalises over: a path answered with a body and a media
    /// type, one answered a status of its own, the method the handler branches on, a path it
    /// falls through to its own default on, a path it never ends a response for, a status no
    /// response can carry, and a port the program bound no server on.
    #[test]
    fn the_server_a_program_registers_answers_what_its_handler_produced() {
        let source = r#"
            const http = require('http');
            http.createServer((req, res) => {
                if (req.url === '/health') {
                    res.writeHead(200, { 'Content-Type': 'text/plain' });
                    res.end('ok');
                } else if (req.method === 'POST' && req.url === '/jobs') {
                    res.writeHead(202);
                    res.end('queued');
                } else if (req.url === '/silent') {
                    /* nothing: this request is never answered */
                } else if (req.url === '/impossible') {
                    res.statusCode = 9000;
                    res.end('out of range');
                } else {
                    res.writeHead(500);
                    res.end('boom');
                }
            }).listen(8080);
        "#;
        let (process, start) = started(source);
        assert_eq!(
            start.listening,
            vec![8080],
            "case \"the port the program bound\": expected 8080, got {:?} ({:?})",
            start.listening,
            start.failure
        );
        /// What one row expects of the request it names: the status, the media type where the
        /// handler named one and the body — and `None` for a request the handler answers
        /// nothing for.
        type Expected = Option<(u16, Option<&'static str>, &'static str)>;

        let rows: &[(&str, i32, &str, &str, Expected)] = &[
            (
                "a path answered with a body and a media type",
                8080,
                "GET",
                "/health",
                Some((200, Some("text/plain"), "ok")),
            ),
            (
                "a path the handler answers a status of its own",
                8080,
                "POST",
                "/jobs",
                Some((202, None, "queued")),
            ),
            (
                "the same path with the method the handler does not branch to",
                8080,
                "GET",
                "/jobs",
                Some((500, None, "boom")),
            ),
            (
                "a path the handler falls through to its default on",
                8080,
                "GET",
                "/elsewhere",
                Some((500, None, "boom")),
            ),
            (
                "a path the handler never ends a response for",
                8080,
                "GET",
                "/silent",
                None,
            ),
            (
                "a status no response can carry, which is no response at all",
                8080,
                "GET",
                "/impossible",
                None,
            ),
            (
                "a port the program bound no server on",
                8081,
                "GET",
                "/health",
                None,
            ),
        ];
        for (case, port, method, path, expected) in rows {
            let run = process.serve(*port, method, path);
            let answered = run.answer.as_ref().map(|answer| {
                (
                    answer.status,
                    answer.content_type.clone(),
                    String::from_utf8_lossy(&answer.body).to_string(),
                )
            });
            let wanted = expected.map(|(status, content_type, body)| {
                (
                    status,
                    content_type.map(str::to_string),
                    body.to_string(),
                )
            });
            assert_eq!(
                answered, wanted,
                "case {case:?}: expected {wanted:?}, got {answered:?} ({:?})",
                run.failure
            );
        }
    }

    /// RULE: the program reads its own environment and command line, writes to the container's
    /// two streams, and reaches NO module this runtime does not install — a `require` of one
    /// that would reach the host throws the way a module that is not there does.
    #[test]
    fn a_program_reads_its_environment_and_reaches_no_host_module() {
        let mut environment = BTreeMap::new();
        environment.insert("PORT".to_string(), "9001".to_string());
        let source = r#"
            console.log('port=' + process.env.PORT);
            console.error('argv=' + process.argv.length);
            const reached = [];
            for (const name of ['fs', 'net', 'child_process', 'worker_threads', 'vm', 'http']) {
                try { require(name); reached.push(name); } catch (error) { }
            }
            console.log('reached=' + reached.join(','));
            require('http').createServer((req, res) => res.end('served')).listen(
                Number(process.env.PORT)
            );
        "#;
        let (_process, start) = NodeProcess::start(
            source,
            &environment,
            &["/usr/local/bin/node".to_string(), "-e".to_string()],
        )
        .expect("the engine stands up in this process");
        assert!(
            start.failure.is_none(),
            "case \"a program reading its own environment\": expected no failure, got {:?}",
            start.failure
        );
        assert!(
            start.stdout.contains("port=9001"),
            "case \"the environment the container gave it\": expected port=9001, got {:?}",
            start.stdout
        );
        assert!(
            start.stdout.contains("reached=http"),
            "case \"the modules a program can reach\": expected only http, got {:?}",
            start.stdout
        );
        assert!(
            start.stderr.contains("argv=2"),
            "case \"the stream a program writes errors on\": expected argv=2, got {:?}",
            start.stderr
        );
        assert_eq!(
            start.listening,
            vec![9001],
            "case \"a port named out of the environment\": expected 9001, got {:?}",
            start.listening
        );
    }

    /// RULE: a program listening on SEVERAL ports has one server per port, and a request is
    /// answered by the server listening on the port it was addressed to — never by another of
    /// the program's servers.
    #[test]
    fn each_port_is_answered_by_the_server_listening_on_it() {
        let source = r#"
            const http = require('http');
            http.createServer((req, res) => res.end('application')).listen(8080);
            http.createServer((req, res) => res.end('admin')).listen(9090);
        "#;
        let (process, start) = started(source);
        assert_eq!(
            start.listening,
            vec![8080, 9090],
            "case \"the ports the program bound\": expected both, got {:?} ({:?})",
            start.listening,
            start.failure
        );
        for (case, port, expected) in [
            ("the port the first server bound", 8080, Some("application")),
            ("the port the second server bound", 9090, Some("admin")),
            ("a port neither bound", 7070, None),
        ] {
            let run = process.serve(port, "GET", "/");
            let body = run
                .answer
                .as_ref()
                .map(|answer| String::from_utf8_lossy(&answer.body).to_string());
            assert_eq!(
                body.as_deref(),
                expected,
                "case {case:?}: expected {expected:?}, got {body:?}"
            );
        }
    }

    /// RULE: a `listen` for a port no port number holds is refused the way the runtime itself
    /// refuses one, so nothing is recorded as listening there.
    #[test]
    fn a_port_no_port_number_holds_is_refused() {
        let source = "require('http').createServer((req, res) => res.end('ok')).listen(99999);";
        let (process, start) =
            NodeProcess::start(source, &BTreeMap::new(), &[]).expect("the engine stands up");
        assert!(
            start.listening.is_empty(),
            "case \"a port outside the range a port number holds\": expected nothing listening, \
             got {:?}",
            start.listening
        );
        assert!(
            start
                .failure
                .as_deref()
                .is_some_and(|failure| failure.contains("99999")),
            "case \"a port outside the range a port number holds\": expected the refusal to name \
             it, got {:?}",
            start.failure
        );
        let run = process.serve(99_999, "GET", "/");
        assert!(
            run.answer.is_none(),
            "case \"a request to that port\": expected nothing answering, got {:?}",
            run.answer
        );
    }

    /// RULE: a run that loops without exit is STOPPED by the engine's own bounds rather than
    /// held for ever, and the process it was in still answers afterwards.
    #[test]
    fn a_run_that_never_returns_is_stopped_by_the_engines_bounds() {
        let source = r#"
            require('http').createServer((req, res) => {
                if (req.url === '/spin') { for (;;) { } }
                res.end('ok');
            }).listen(8080);
        "#;
        let (process, start) = started(source);
        assert_eq!(
            start.listening,
            vec![8080],
            "case \"the port the program bound\": expected 8080, got {:?}",
            start.listening
        );
        let spun = process.serve(8080, "GET", "/spin");
        assert!(
            spun.answer.is_none() && spun.failure.is_some(),
            "case \"a handler that loops without exit\": expected the run to be stopped, got \
             {:?} / {:?}",
            spun.answer,
            spun.failure
        );
        let after = process.serve(8080, "GET", "/health");
        assert!(
            after.answer.is_some(),
            "case \"the process after a stopped run\": expected it to answer, got {:?}",
            after.failure
        );
    }
}
