// SPDX-License-Identifier: CC0-1.0

//! The ASYNC CONTEXT a run propagates through its asynchronous work: the store a call is
//! made under, kept across the suspension and resumption of the work it started.
//!
//! A node program's request-scoped context — a trace id, a tenant, a logger — is held in an
//! `AsyncLocalStorage` and read back AFTER an `await`, so a context that lives only for the
//! synchronous extent of the call that entered it is no context at all. What makes the store
//! survive is that it is attached to the asynchronous WORK rather than to the call stack:
//! every promise is created under the context in flight, and the reactions of that promise
//! (which is what an `await` resumes through) run under the context the promise carries.
//!
//! Those events are the engine's, not this runtime's: the engine creates the promise an
//! `await` suspends on and resumes the function from that promise's own settling, with no
//! JavaScript of ours in between. So the host reports them — the promise events it is told
//! about ([`super::install_host`]'s tracking switch and the hook [`super`] installs on the
//! engine) — and this module is where they are KEPT:
//!
//! * a context is a map from one storage to the store entered on it, copied when a call
//!   enters one, so the context a suspended call resumes under is the map it suspended with
//!   and no later writer's;
//! * `init` attaches the context in flight to the promise just created — every promise, the
//!   empty context included, so a continuation always runs under its own promise's context
//!   and never under one some other work entered;
//! * `resolve` — the settling of a promise, which is what QUEUES the work continuing it —
//!   puts a job that ENTERS that promise's context immediately ahead of that work, and that
//!   job queues the one that leaves the context again immediately behind it; so two promises
//!   settled in the same pass each hand their own context to their own continuation, however
//!   their work is interleaved;
//! * a callback REGISTERED with `.then` is bound to the context that registration was made
//!   under, which is the context such a callback runs under; `before` and `after`, which the
//!   engine reports around one reaction of a promise, enter and leave the context that
//!   promise carries;
//! * what a call made under ANOTHER context answers is re-stated as a promise of the context
//!   in flight (`inherit`), because the caller awaits it where IT stands: the work that
//!   continues after that await is the caller's and reads the caller's store;
//! * nothing is attached while no program has asked for a context at all: the storage asks
//!   the host to report promise events the first time one is entered ([`ASYNC_CONTEXT_SOURCE`]'s
//!   `enable`), so a run that holds no store pays nothing for this.
//!
//! The surface here is the RUNTIME's ([`super::runtime`] takes it off the global object and
//! publishes it on the protocol object); the `AsyncLocalStorage` and `AsyncResource` a
//! program holds are the `async_hooks` core module's view of it
//! ([`super::core_modules`]'s `async_hooks`).

/// The source of the async-context manager, evaluated as a unit of the runtime's own
/// internals before the runtime itself.
pub(super) const ASYNC_CONTEXT_SOURCE: &str = r##"
// The installer the runtime calls with the host's tracking switch, and takes off the global
// object again once it has run.
globalThis.__installAsyncContext = function (tracking) {
    // The promise facilities this manager queues its own work on, held as the language
    // states them: a program that replaces `Promise.prototype.then` with one of its own
    // changes what ITS promises do and nothing of how a context is carried.
    var nativeThen = Promise.prototype.then;
    var nativeResolve = Promise.resolve;

    // The context of a call made under no store at all: every reading of a storage answers
    // `undefined` for it.
    var EMPTY = new Map();

    // The context the call in flight is made under.
    var current = EMPTY;

    // The contexts the reactions now in flight interrupted, innermost last: one entry per
    // `before` the host has reported and not yet followed with its `after`.
    var interrupted = [];

    // The context each promise was CREATED under, which is the context its own reactions —
    // the resumption of an `await` among them — are run under. Weakly held, so a promise
    // nothing refers to any more is collected with its context.
    var carried = new WeakMap();

    // Whether the host is reporting promise events at all. Nothing is reported until a
    // program enters a store, so a run that holds none pays nothing.
    var reporting = false;

    // Whether a promise event is being handled. The bookkeeping below creates no promise, so
    // this only ever guards against an engine reporting an event raised by the handling of
    // another.
    var handling = false;

    // Whether this manager is queueing a job of its own, and the promises it queued them on:
    // its own promises carry no context and are not work of the program at all, so no event
    // of theirs is one to keep.
    var queueing = false;
    var ours = new WeakSet();

    function enable() {
        if (reporting) {
            return;
        }
        reporting = true;
        if (typeof tracking === 'function') {
            tracking(true);
        }
    }

    function frameOf(held) {
        return held instanceof Map ? held : EMPTY;
    }

    // The context `frame` is, with `store` entered on `storage`: a COPY, so a context a
    // suspended call is holding is never written to by the call that resumes next.
    function withStore(frame, storage, store) {
        var next = new Map(frame);
        next.set(storage, store);
        return next;
    }

    function withoutStore(frame, storage) {
        if (!frame.has(storage)) {
            return frame;
        }
        var next = new Map(frame);
        next.delete(storage);
        return next;
    }

    function enter(storage, store) {
        enable();
        var held = current;
        current = withStore(current, storage, store);
        return held;
    }

    function exit(storage) {
        var held = current;
        current = withoutStore(current, storage);
        return held;
    }

    function restore(held) {
        current = frameOf(held);
    }

    function runIn(frame, callback, bound, args) {
        var held = current;
        current = frameOf(frame);
        try {
            return callback.apply(bound, args === undefined || args === null ? [] : args);
        } finally {
            current = held;
        }
    }

    // The value a call made UNDER another context answers, as the context in flight NOW holds
    // it: a thenable is re-stated as a promise created here, so the work that continues after
    // the CALLER awaits it is the caller's work and runs under the caller's context rather
    // than under the one the call it is waiting for was made in.
    //
    // Anything that is not a thenable is answered as it stands: there is nothing to continue.
    function inherit(answered) {
        if (
            answered === null
            || typeof answered !== 'object'
            || typeof answered.then !== 'function'
        ) {
            return answered;
        }
        return nativeThen.call(
            nativeResolve.call(Promise, answered),
            function (held) { return held; },
            function (raised) { throw raised; }
        );
    }

    // "Binds the given function to the current execution context": the context the bind was
    // made under is the one the call runs under, however much later it is made.
    function bind(callback) {
        if (typeof callback !== 'function') {
            return callback;
        }
        var frame = current;
        return function () {
            return runIn(frame, callback, this, Array.prototype.slice.call(arguments));
        };
    }

    // A callback REGISTERED with `.then` runs under the context that registration was made
    // under — which is what the standard mechanism gives such a callback, and is why the
    // registration is where the context is taken rather than the settling. The engine's own
    // `await` does not reach this method at all: it is resumed from the awaited promise's
    // settling ([`resumeUnder`]), which is where that context is handed over.
    //
    // Nothing is wrapped while no program has entered a store, so a run that holds no context
    // registers its callbacks exactly as the language states them.
    Promise.prototype.then = function (onFulfilled, onRejected) {
        if (!reporting) {
            return nativeThen.call(this, onFulfilled, onRejected);
        }
        return nativeThen.call(this, bind(onFulfilled), bind(onRejected));
    };

    // One promise event the host reported: `init` for a promise just created, with the
    // promise whose reaction created it (`parent`, absent for one created by a call of its
    // own); `before` and `after` around one reaction of a promise; `resolve` when a promise
    // is settled, which is when the engine queues the work that continues it.
    function promiseEvent(kind, promise, parent) {
        if (handling || queueing) {
            return;
        }
        if (promise !== null && typeof promise === 'object' && ours.has(promise)) {
            return;
        }
        handling = true;
        try {
            if (kind === 'init') {
                // EVERY promise created from here on carries the context it was created
                // under, the empty one included: the context a promise's continuation runs
                // under is then that promise's own, so no continuation is ever left running
                // under a context some other work entered.
                if (promise !== null && typeof promise === 'object') {
                    carried.set(promise, current);
                }
            } else if (kind === 'before') {
                interrupted.push(current);
                var entered = promise === null || typeof promise !== 'object'
                    ? undefined
                    : carried.get(promise);
                current = entered === undefined ? EMPTY : entered;
            } else if (kind === 'after') {
                current = interrupted.length === 0 ? EMPTY : interrupted.pop();
            } else if (kind === 'resolve') {
                resumeUnder(promise);
            }
        } finally {
            handling = false;
        }
    }

    // Queue `callback` as a job of this run, on a promise of this manager's own: nothing of
    // the program is reacted to, so queueing work here neither settles nor marks as handled
    // any promise a program holds.
    function queueJob(callback) {
        var held = queueing;
        queueing = true;
        try {
            var settled = nativeResolve.call(Promise);
            ours.add(settled);
            ours.add(nativeThen.call(settled, callback));
        } finally {
            queueing = held;
        }
    }

    // The context the work a settled promise continues is run under.
    //
    // Settling a promise is what queues that work, and the engine resumes a suspended
    // function from it with no JavaScript of ours in between — so the context is entered by a
    // job queued HERE, which the settling puts immediately ahead of the work it queues, and
    // left again by a job that job queues, which lands immediately behind it. Two promises
    // settled in the same pass therefore each hand their own context to their own
    // continuation, however their work is interleaved.
    function resumeUnder(promise) {
        if (promise === null || typeof promise !== 'object') {
            return;
        }
        var held = carried.get(promise);
        var frame = held === undefined ? EMPTY : held;
        queueJob(function () {
            current = frame;
            queueJob(function () {
                current = EMPTY;
            });
        });
    }

    return Object.freeze({
        enable: enable,
        current: function () { return current; },
        restore: restore,
        enter: enter,
        exit: exit,
        storeOf: function (storage) { return current.get(storage); },
        runIn: runIn,
        inherit: inherit,
        bind: bind,
        promiseEvent: promiseEvent
    });
};
"##;
