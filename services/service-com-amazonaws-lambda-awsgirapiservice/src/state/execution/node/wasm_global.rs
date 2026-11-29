// SPDX-License-Identifier: CC0-1.0

//! The `WebAssembly` GLOBAL a managed `nodejs*` runtime defines, in the language the handler
//! is written in.
//!
//! The managed runtimes are stock Node.js, so `WebAssembly` is one of the names a handler
//! reads off the global object without importing anything: a module it hands
//! `WebAssembly.instantiate` is compiled and its exported functions compute, and a buffer
//! that is no module is refused with a `CompileError`. This source is the specification's
//! object model — `Module`, `Instance`, `Global`, `Memory`, the three error classes and the
//! four namespace functions — over the engine that actually runs the bytes
//! ([`super::wasm`]), reached through the one protocol object host and runtime share.
//!
//! Nothing here interprets or synthesises anything: every answer an exported function gives
//! is what the interpreter computed for the module the caller supplied, and every refusal
//! carries the engine's own text for the failure under the error class the specification
//! states for it.
//!
//! Two things of the specification are NOT here, and are absent rather than imitated:
//!
//! * an IMPORT — this engine supplies an instance with nothing, so a module declaring one is
//!   refused `LinkError` naming the import that cannot be satisfied, rather than linked
//!   against a value that would not be the one the caller passed;
//! * a `Table`, and the `buffer` of a memory an instance EXPORTS — a JavaScript view onto an
//!   instance's live linear memory is not something this engine can hand out, so an exported
//!   memory is not reflected into the exports object at all. The instance holds it, and the
//!   module's own functions compute with it.
//!
//! It is installed by the runtime before any module of the deployment package is loaded
//! ([`super::runtime`]'s `installGlobals`), exactly as the WHATWG globals beside it are
//! ([`super::web_globals`]), and the installer is taken off the global object as soon as it
//! has run.

/// The source of the `WebAssembly` namespace, evaluated once per invocation as a unit of the
/// runtime's own internals.
pub(super) const WASM_GLOBAL_SOURCE: &str = r##"
// The installer the runtime calls with its own `require`, and takes off the global object
// again once it has run.
globalThis.__installWebAssembly = function (require) {
    'use strict';

    var runtime = globalThis.__lambdaRuntime;
    var Buffer = require('buffer').Buffer;

    // How many bytes one page of linear memory is: "a page size of 64KiB".
    var PAGE_BYTES = 65536;

    // ------------------------------------------------------------------ the error classes

    // One of the three error classes the specification states, as a class whose instances
    // are `Error`s carrying that class's own name — which is what a caller catches by type
    // and what the runtime reports as the invocation's `errorType`.
    function errorClass(name) {
        var Raised = function (message) {
            var held = new Error(message === undefined ? '' : String(message));
            this.message = held.message;
            this.stack = held.stack;
        };
        Raised.prototype = Object.create(Error.prototype);
        Raised.prototype.constructor = Raised;
        Raised.prototype.name = name;
        try {
            Object.defineProperty(Raised, 'name', { value: name, configurable: true });
        } catch (error) {
            // A class whose own name cannot be stated still carries it on its instances,
            // which is what the class is caught and reported by.
        }
        return Raised;
    }

    var CompileError = errorClass('CompileError');
    var LinkError = errorClass('LinkError');
    var RuntimeError = errorClass('RuntimeError');

    // The failure the engine reported, as the error the specification states for its class.
    // A conversion failure is the language's own `TypeError`, as it is in the specification.
    function failureOf(answered) {
        var message = answered.message === undefined ? '' : String(answered.message);
        if (answered.error === 'CompileError') {
            return new CompileError(message);
        }
        if (answered.error === 'LinkError') {
            return new LinkError(message);
        }
        if (answered.error === 'RuntimeError') {
            return new RuntimeError(message);
        }
        return new TypeError(message);
    }

    // ------------------------------------------------------------------ values

    // The bytes of a `BufferSource`, as the engine takes them.
    function bytesOf(source) {
        if (source instanceof ArrayBuffer) {
            return Buffer.from(new Uint8Array(source)).toString('hex');
        }
        if (ArrayBuffer.isView(source)) {
            var view = new Uint8Array(source.buffer, source.byteOffset, source.byteLength);
            return Buffer.from(view).toString('hex');
        }
        throw new TypeError(
            'WebAssembly: Argument 0 must be a buffer source'
        );
    }

    // One argument as the engine reads it: a `bigint` in its own decimal spelling, which is
    // the only thing an `i64` parameter takes, and every other value as the number the
    // language converts it to.
    function argumentText(value) {
        if (typeof value === 'bigint') {
            return value.toString();
        }
        if (value === undefined || value === null) {
            return 'undefined';
        }
        return String(Number(value));
    }

    // One value the engine answered, as JavaScript holds it: a `bigint` for an `i64`, which
    // is what the specification converts that type to, and a number for the rest.
    function valueOf(held) {
        if (held.type === 'i64') {
            return BigInt(held.value);
        }
        return Number(held.value);
    }

    // What a call answers: nothing for a function that returns nothing, the one value it
    // returns, and the list of them for a function returning several.
    function resultOf(answered) {
        if (answered.error !== undefined) {
            throw failureOf(answered);
        }
        var values = answered.values === undefined ? [] : answered.values;
        if (values.length === 0) {
            return undefined;
        }
        if (values.length === 1) {
            return valueOf(values[0]);
        }
        return values.map(valueOf);
    }

    // ------------------------------------------------------------------ Module

    // "A WebAssembly.Module object contains stateless WebAssembly code that has already been
    // compiled": the compilation happens here, so a buffer that is no module throws its
    // `CompileError` from this constructor.
    //
    // `entry` is the CALL the compilation was asked for by, which that failure names: the
    // engine of a managed runtime words it `WebAssembly.<entry>(): …`, so each of the three
    // calls that compile names itself.
    function compiled(entry, bytes) {
        var held = Object.create(Module.prototype);
        var answered = runtime.wasmCompile(entry, bytesOf(bytes));
        if (answered.error !== undefined) {
            throw failureOf(answered);
        }
        held._handle = answered.handle;
        held._imports = answered.imports === undefined ? [] : answered.imports;
        held._exports = answered.exports === undefined ? [] : answered.exports;
        return held;
    }

    function Module(bytes) {
        var held = compiled('Module', bytes);
        this._handle = held._handle;
        this._imports = held._imports;
        this._exports = held._exports;
    }

    // "Returns an array containing descriptions of all the declared exports": the exports the
    // compiled module DECLARES, each with the name it is exported under and its kind.
    Module.exports = function (held) {
        if (!(held instanceof Module)) {
            throw new TypeError('WebAssembly.Module.exports(): Argument 0 must be a WebAssembly.Module');
        }
        return held._exports.map(function (declared) {
            return { name: declared.name, kind: declared.kind };
        });
    };

    Module.imports = function (held) {
        if (!(held instanceof Module)) {
            throw new TypeError('WebAssembly.Module.imports(): Argument 0 must be a WebAssembly.Module');
        }
        return held._imports.map(function (declared) {
            return { module: declared.module, name: declared.name, kind: declared.kind };
        });
    };

    // "Returns a copy of the contents of all custom sections": this engine keeps none of a
    // module's custom sections, so there is nothing of the kind to copy.
    Module.customSections = function () {
        return [];
    };

    // ------------------------------------------------------------------ Instance

    // The global an instance EXPORTS, as the specification's `Global` object over the value
    // the instance itself holds: reading it reads what the module sees, and setting a mutable
    // one is what the module sees afterwards.
    function exportedGlobal(handle, name) {
        var held = {};
        Object.defineProperty(held, 'value', {
            enumerable: true,
            get: function () {
                return resultOf(runtime.wasmGlobal(handle, name));
            },
            set: function (value) {
                resultOf(runtime.wasmSetGlobal(handle, name, argumentText(value)));
            }
        });
        held.valueOf = function () {
            return resultOf(runtime.wasmGlobal(handle, name));
        };
        return held;
    }

    // The function an instance exports, as a callable: every call RUNS the module's own body
    // in the interpreter, so what it answers is what the module computed for the arguments
    // this call carried.
    function exportedFunction(handle, name) {
        var called = function () {
            var args = [];
            for (var index = 0; index < arguments.length; index += 1) {
                args.push(argumentText(arguments[index]));
            }
            return resultOf(runtime.wasmCall(handle, name, args));
        };
        try {
            Object.defineProperty(called, 'name', { value: name, configurable: true });
        } catch (error) {
            // A callable whose name cannot be stated is still the export it is.
        }
        return called;
    }

    // "A WebAssembly.Instance object is a stateful, executable instance of a Module":
    // instantiating is what makes the module's functions callable, so it happens here.
    function Instance(held, imports) {
        if (!(held instanceof Module)) {
            throw new TypeError('WebAssembly.Instance(): Argument 0 must be a WebAssembly.Module');
        }
        var answered = runtime.wasmInstantiate(held._handle);
        if (answered.error !== undefined) {
            throw failureOf(answered);
        }
        var handle = answered.handle;
        // The exports object carries ONLY what the instance exports, under the names the
        // engine reported: an own data property per name, on an object with no prototype, so a
        // module exporting a name the language gives a meaning to (`__proto__`) exports that
        // name and nothing else.
        var exported = Object.create(null);
        var declared = answered.exports === undefined ? [] : answered.exports;
        for (var index = 0; index < declared.length; index += 1) {
            var entry = declared[index];
            var value = null;
            if (entry.kind === 'function') {
                value = exportedFunction(handle, entry.name);
            } else if (entry.kind === 'global') {
                value = exportedGlobal(handle, entry.name);
            }
            // A memory or a table this instance exports is held by the instance itself: this
            // engine hands out no JavaScript view onto either (see this module's docs), so it
            // is not reflected here rather than reflected as something it is not.
            if (value !== null) {
                Object.defineProperty(exported, entry.name, {
                    value: value,
                    enumerable: true,
                    writable: false,
                    configurable: false
                });
            }
        }
        this._handle = handle;
        // "The exports object is immutable": what instantiation produced is what a caller
        // reads, and nothing can be added to it afterwards.
        this.exports = Object.freeze(exported);
    }

    // ------------------------------------------------------------------ Global and Memory

    // "A WebAssembly.Global object represents a global variable instance, accessible from
    // both JavaScript and importable/exportable across one or more WebAssembly.Module
    // instances": a global built HERE is the caller's own value box, so it holds exactly what
    // the caller put in it.
    function Global(descriptor, value) {
        var type = descriptor && descriptor.value !== undefined ? String(descriptor.value) : '';
        var mutable = descriptor ? descriptor.mutable === true : false;
        var held = type === 'i64'
            ? (value === undefined ? BigInt(0) : BigInt(value))
            : (value === undefined ? 0 : Number(value));
        Object.defineProperty(this, 'value', {
            enumerable: true,
            get: function () {
                return held;
            },
            set: function (replacement) {
                if (!mutable) {
                    throw new TypeError('WebAssembly.Global.value: Can\'t set the value of an immutable global');
                }
                held = type === 'i64' ? BigInt(replacement) : Number(replacement);
            }
        });
        this.valueOf = function () {
            return held;
        };
    }

    // "A WebAssembly.Memory object is a resizable ArrayBuffer": a memory built HERE is the
    // caller's own buffer, which is what it is for — `grow` resizes it, keeping the bytes it
    // already held.
    function Memory(descriptor) {
        var initial = descriptor && descriptor.initial !== undefined
            ? Number(descriptor.initial)
            : 0;
        var maximum = descriptor && descriptor.maximum !== undefined
            ? Number(descriptor.maximum)
            : undefined;
        if (!(initial >= 0)) {
            throw new RangeError('WebAssembly.Memory(): Property \'initial\' must be a valid memory size');
        }
        var pages = Math.floor(initial);
        this.buffer = new ArrayBuffer(pages * PAGE_BYTES);
        this.grow = function (delta) {
            var added = Math.floor(Number(delta));
            if (!(added >= 0)) {
                throw new RangeError('WebAssembly.Memory.grow(): Argument 0 must be a valid memory size');
            }
            var before = pages;
            if (maximum !== undefined && before + added > maximum) {
                throw new RangeError('WebAssembly.Memory.grow(): Unable to grow instance memory');
            }
            var grown = new ArrayBuffer((before + added) * PAGE_BYTES);
            new Uint8Array(grown).set(new Uint8Array(this.buffer));
            this.buffer = grown;
            pages = before + added;
            return before;
        };
    }

    // ------------------------------------------------------------------ the namespace

    // "Returns a Promise that resolves to a WebAssembly.Module": the compilation itself is
    // the engine's, and a buffer that is no module REJECTS with its `CompileError`.
    function compile(bytes) {
        return new Promise(function (resolve, reject) {
            try {
                resolve(compiled('compile', bytes));
            } catch (error) {
                reject(error);
            }
        });
    }

    // "The primary API for compiling and instantiating WebAssembly code": handed bytes it
    // answers both the module and the instance, and handed a module it answers the instance
    // alone — which is exactly what the two overloads of the specification state.
    function instantiate(source, imports) {
        return new Promise(function (resolve, reject) {
            try {
                if (source instanceof Module) {
                    resolve(new Instance(source, imports));
                    return;
                }
                var module = compiled('instantiate', source);
                resolve({ module: module, instance: new Instance(module, imports) });
            } catch (error) {
                reject(error);
            }
        });
    }

    // "Returns true if the bytes form a valid wasm module": the validator's own answer, and
    // `false` for nothing else. An argument that is no buffer source at all is the `TypeError`
    // the specification states for it, raised by the conversion itself rather than reported as
    // a module that did not validate.
    function validate(bytes) {
        return runtime.wasmValidate(bytesOf(bytes)) === true;
    }

    var namespace = {
        Module: Module,
        Instance: Instance,
        Global: Global,
        Memory: Memory,
        CompileError: CompileError,
        LinkError: LinkError,
        RuntimeError: RuntimeError,
        compile: compile,
        instantiate: instantiate,
        validate: validate
    };

    // A name the engine already defines is the engine's own and is left as it is, exactly as
    // the WHATWG installer beside this one leaves one: this source completes the global
    // surface rather than replacing what the language states.
    if (globalThis.WebAssembly === undefined) {
        globalThis.WebAssembly = namespace;
    }
};
"##;
