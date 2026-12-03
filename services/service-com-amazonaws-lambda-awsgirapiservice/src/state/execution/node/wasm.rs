// SPDX-License-Identifier: CC0-1.0

//! The WebAssembly ENGINE the `WebAssembly` global of a Node.js run stands on.
//!
//! The managed `nodejs*` runtimes are stock Node.js, where `WebAssembly` is part of the
//! global surface a handler is evaluated against: a module a handler hands it is COMPILED
//! and its exported functions RUN, and a buffer that is no module at all is refused with the
//! `CompileError` the specification states for it. So the bytes have to be executed, and
//! that is what this module does — the compiler, the validator and the interpreter are
//! `wasmi`'s, a WebAssembly interpreter written in Rust, and nothing here synthesises an
//! answer for a module nothing ran.
//!
//! What the guest sees is [`super::wasm_global`]'s `WebAssembly` namespace, which is the
//! specification's own object model (`Module`, `Instance`, `compile`, `instantiate`,
//! `validate`, the three error classes) over the four calls this module publishes. The
//! values cross as JSON documents and hexadecimal bytes, exactly as the digest and
//! compression computations beside it do ([`super::digest`], [`super::compress`]), so the
//! engine surface stays a string in and a string out.
//!
//! It reaches NOTHING of the host: there is no WASI here and no import this emulator
//! supplies, so an instance holds its own linear memory, its own tables and its own globals
//! and can compute with nothing else. Every run of guest code is bounded by the engine's own
//! FUEL ([`FUEL_PER_CALL`]), so a module that loops without end is stopped by the
//! interpreter rather than by the wall clock, and the sizes the host materialises for a run
//! are bounded as well: the source a module is compiled from ([`MAX_MODULE_BYTES`]), how many
//! modules and instances one environment holds ([`MAX_MODULES`], [`MAX_INSTANCES`]), and what
//! ONE instance may allocate ([`MAX_INSTANCE_MEMORY_BYTES`], [`MAX_TABLE_ELEMENTS`]) — which,
//! with the count of instances bounded, is what bounds an environment together. A call that
//! nests without end is stopped by the interpreter's own stack, which answers the trap for it;
//! the tests drive both that and the fuel.

use std::sync::{Arc, Mutex, PoisonError};

use ::serde_json::{json, Value as Json};
use ::wasmi::{Engine, Instance, Linker, Module, Store, StoreLimits, StoreLimitsBuilder, Val};

/// How much interpreter fuel ONE call of an exported function may spend.
///
/// Fuel is the interpreter's own step budget, so this is the ceiling on the work one call
/// does — the bound that stops a module whose loop never ends. It is the only bound on that
/// work: the host hands the call to the interpreter and stands outside it until it answers,
/// so the function's own `Timeout` cannot interrupt one. The figure is this emulator's own,
/// chosen so that a call which spends it all has had a few seconds of interpretation — far
/// more than a module computes in, and short enough that an unending one is answered rather
/// than waited on. A call that spends it is reported as the trap it is.
const FUEL_PER_CALL: u64 = 25_000_000;

/// How many bytes one module's source may be, before it is compiled.
const MAX_MODULE_BYTES: usize = 8 * 1024 * 1024;

/// How many modules one execution environment may hold compiled.
const MAX_MODULES: usize = 32;

/// How many instances one execution environment may hold standing, and so how many linear
/// memories and tables it may hold: an instance holds at most one memory and one table of its
/// own.
const MAX_INSTANCES: usize = 16;

/// How much linear memory ONE instance may hold — the store's limit is per memory rather than
/// a total over them, so what an execution environment may hold together is this times
/// [`MAX_INSTANCES`] (256 MiB), which is the figure that bounds this process.
const MAX_INSTANCE_MEMORY_BYTES: usize = 16 * 1024 * 1024;

/// How many elements ONE table may hold, per memory the same way: at most
/// [`MAX_INSTANCES`] tables of this many elements together.
const MAX_TABLE_ELEMENTS: usize = 1 << 16;

/// The WebAssembly engine of ONE execution environment: the compiler, the store every
/// instance of this environment lives in, and the modules and instances the guest holds
/// handles to.
///
/// A handle is the INDEX of the module or instance in these lists, which is what the guest's
/// `Module` and `Instance` objects carry: the guest can therefore name nothing but a module
/// this engine compiled for it, and a value that is no handle at all names none.
pub(super) struct Workshop {
    store: Store<StoreLimits>,
    modules: Vec<Module>,
    instances: Vec<Instance>,
}

impl Workshop {
    /// Stand up the engine of one execution environment.
    ///
    /// Fuel metering is on, so every call below runs under [`FUEL_PER_CALL`], and the store's
    /// own limits bound what one instance of this environment may allocate — which, with the
    /// count of instances bounded too, is what bounds the environment together.
    pub(super) fn new() -> Self {
        let mut config = ::wasmi::Config::default();
        config.consume_fuel(true);
        let engine = Engine::new(&config);
        let limits = StoreLimitsBuilder::new()
            .memory_size(MAX_INSTANCE_MEMORY_BYTES)
            .memories(MAX_INSTANCES)
            .tables(MAX_INSTANCES)
            .table_elements(MAX_TABLE_ELEMENTS)
            .instances(MAX_INSTANCES)
            .build();
        let mut store = Store::new(&engine, limits);
        store.limiter(|limits| limits);
        Self {
            store,
            modules: Vec::new(),
            instances: Vec::new(),
        }
    }

    /// Whether `bytes` are a module this engine can compile, which is what
    /// `WebAssembly.validate` answers.
    fn validate(&self, bytes: &[u8]) -> bool {
        bytes.len() <= MAX_MODULE_BYTES
            && Module::validate(self.store.engine(), bytes).is_ok()
    }

    /// Compile `bytes` into a module of this environment: the handle the guest holds it by,
    /// and the imports and exports the module DECLARES, which is what
    /// `WebAssembly.Module.imports`/`.exports` report.
    ///
    /// `entry` is the call the guest made (`compile`, `instantiate`, `Module`), which every
    /// failure below names: the engine of a managed runtime words a compile failure as
    /// `WebAssembly.<entry>(): <what is wrong> @+<offset>`, so the sentence says which call
    /// refused the bytes.
    fn compile(&mut self, entry: &str, bytes: &[u8]) -> Json {
        let refusal = |what: &str| refused("CompileError", &format!("WebAssembly.{entry}(): {what}"));
        if bytes.len() > MAX_MODULE_BYTES {
            return refusal(&format!(
                "the module is larger than the {MAX_MODULE_BYTES} bytes this runtime compiles"
            ));
        }
        if self.modules.len() >= MAX_MODULES {
            return refusal(&format!(
                "this execution environment holds the maximum of {MAX_MODULES} compiled modules"
            ));
        }
        // The HEADER is the one part of the binary format whose failure a managed runtime's
        // engine words from the bytes themselves ([`header_failure`]), so a buffer that is no
        // module at all is refused in those words; everything past it is the compiler's own
        // account of what it could not read.
        if let Some(what) = header_failure(bytes) {
            return refusal(&what);
        }
        let module = match Module::new(self.store.engine(), bytes) {
            Ok(module) => module,
            Err(error) => return refusal(&error.to_string()),
        };
        let imports: Vec<Json> = module
            .imports()
            .map(|import| {
                json!({
                    "module": import.module(),
                    "name": import.name(),
                    "kind": extern_kind(&import.ty().clone()),
                })
            })
            .collect();
        let exports: Vec<Json> = module
            .exports()
            .map(|export| {
                json!({ "name": export.name(), "kind": extern_kind(&export.ty().clone()) })
            })
            .collect();
        self.modules.push(module);
        json!({
            "handle": self.modules.len() - 1,
            "imports": imports,
            "exports": exports,
        })
    }

    /// Instantiate the module `handle` names: the handle the guest holds the instance by, and
    /// the exports it carries — the name and kind of each, and the current value of each
    /// exported global.
    fn instantiate(&mut self, handle: usize) -> Json {
        let Some(module) = self.modules.get(handle).cloned() else {
            return refused("LinkError", "WebAssembly.instantiate(): no such module");
        };
        if self.instances.len() >= MAX_INSTANCES {
            return refused(
                "LinkError",
                &format!(
                    "WebAssembly.instantiate(): this execution environment holds the maximum \
                     of {MAX_INSTANCES} instances"
                ),
            );
        }
        // An import is a value the EMBEDDER supplies, and this engine supplies none: an
        // instance of it holds its own memory, tables and globals and reaches nothing else.
        // A module that asks for one is told which import could not be satisfied, which is
        // the failure `LinkError` is specified for.
        if let Some(import) = module.imports().next() {
            return refused(
                "LinkError",
                &format!(
                    "WebAssembly.instantiate(): import \"{}\".\"{}\" cannot be satisfied: \
                     this runtime supplies no imports to a WebAssembly instance",
                    import.module(),
                    import.name()
                ),
            );
        }
        let linker = Linker::<StoreLimits>::new(self.store.engine());
        if let Err(refusal) = self.charge_fuel() {
            return refusal;
        }
        // Linking and the start function in one: "if the module declares a start function, it
        // is called". This engine supplies no import, so a failure here is the instance's own
        // — a start function that trapped, or an allocation past the store's limits — which
        // is the runtime failure it is reported as.
        let instance = match linker.instantiate_and_start(&mut self.store, &module) {
            Ok(instance) => instance,
            Err(error) => return refused("RuntimeError", &error.to_string()),
        };
        let exports: Vec<Json> = instance
            .exports(&self.store)
            .map(|export| {
                let kind = match export.ty(&self.store) {
                    ::wasmi::ExternType::Func(_) => "function",
                    ::wasmi::ExternType::Global(_) => "global",
                    ::wasmi::ExternType::Memory(_) => "memory",
                    ::wasmi::ExternType::Table(_) => "table",
                };
                json!({ "name": export.name(), "kind": kind })
            })
            .collect();
        self.instances.push(instance);
        json!({ "handle": self.instances.len() - 1, "exports": exports })
    }

    /// Call the function `name` the instance `handle` exports with `args`, and answer what it
    /// computed.
    fn call(&mut self, handle: usize, name: &str, args: &[String]) -> Json {
        let Some(instance) = self.instances.get(handle).copied() else {
            return refused("RuntimeError", "no such WebAssembly instance");
        };
        let Some(func) = instance.get_func(&self.store, name) else {
            return refused(
                "RuntimeError",
                &format!("WebAssembly instance exports no function \"{name}\""),
            );
        };
        let signature = func.ty(&self.store);
        let mut inputs: Vec<Val> = Vec::with_capacity(signature.params().len());
        for (index, kind) in signature.params().iter().enumerate() {
            let written = args.get(index).map(String::as_str).unwrap_or("");
            match wasm_value(kind, written) {
                Some(value) => inputs.push(value),
                None => {
                    return refused(
                        "TypeError",
                        &format!(
                            "Cannot convert {written} to a WebAssembly {} value",
                            type_name(kind)
                        ),
                    )
                }
            }
        }
        let mut outputs: Vec<Val> = signature
            .results()
            .iter()
            .map(wasm_zero)
            .collect();
        if let Err(refusal) = self.charge_fuel() {
            return refusal;
        }
        if let Err(error) = func.call(&mut self.store, &inputs, &mut outputs) {
            return refused("RuntimeError", &error.to_string());
        }
        json!({ "values": outputs.iter().map(js_value).collect::<Vec<Json>>() })
    }

    /// Charge this environment's store with the fuel ONE run of guest code may spend.
    ///
    /// `Err` where the store refuses the charge, which is where fuel METERING is not on at
    /// all: the call is then refused rather than run, because a run the interpreter does not
    /// meter is a run with no step budget between a module's loop and this process.
    fn charge_fuel(&mut self) -> Result<(), Json> {
        self.store.set_fuel(FUEL_PER_CALL).map_err(|error| {
            refused(
                "RuntimeError",
                &format!("the interpreter's step budget could not be charged: {error}"),
            )
        })
    }

    /// The current value of the global `name` the instance `handle` exports.
    fn global(&mut self, handle: usize, name: &str) -> Json {
        let Some(instance) = self.instances.get(handle).copied() else {
            return refused("RuntimeError", "no such WebAssembly instance");
        };
        match instance.get_global(&self.store, name) {
            Some(global) => json!({ "values": [js_value(&global.get(&self.store))] }),
            None => refused(
                "RuntimeError",
                &format!("WebAssembly instance exports no global \"{name}\""),
            ),
        }
    }

    /// Set the mutable global `name` the instance `handle` exports to `written`.
    fn set_global(&mut self, handle: usize, name: &str, written: &str) -> Json {
        let Some(instance) = self.instances.get(handle).copied() else {
            return refused("RuntimeError", "no such WebAssembly instance");
        };
        let Some(global) = instance.get_global(&self.store, name) else {
            return refused(
                "RuntimeError",
                &format!("WebAssembly instance exports no global \"{name}\""),
            );
        };
        let kind = global.ty(&self.store).content();
        let Some(value) = wasm_value(&kind, written) else {
            return refused(
                "TypeError",
                &format!(
                    "Cannot convert {written} to a WebAssembly {} value",
                    type_name(&kind)
                ),
            );
        };
        match global.set(&mut self.store, value) {
            Ok(()) => json!({ "values": [] }),
            Err(error) => refused("TypeError", &error.to_string()),
        }
    }
}

/// The failure a module's HEADER gives, worded as the engine of a managed runtime words it,
/// or `None` for a header that is a module's.
///
/// A module "begins with the magic word \0asm and a version", and those eight bytes are what
/// a buffer that is no module at all fails on: the sentence states what was expected, what was
/// found in its place, and the offset it was found at — the form every clause of that engine's
/// own decoder carries (`expected <what>, found <bytes> @+<offset>`).
fn header_failure(bytes: &[u8]) -> Option<String> {
    let magic = bytes.get(..4)?;
    if magic != WASM_MAGIC {
        return Some(format!(
            "expected magic word {}, found {} @+0",
            hex_words(WASM_MAGIC),
            hex_words(magic)
        ));
    }
    let version = bytes.get(4..8)?;
    if version != WASM_VERSION {
        return Some(format!(
            "expected version {}, found {} @+4",
            hex_words(WASM_VERSION),
            hex_words(version)
        ));
    }
    None
}

/// The magic word and the version a module's header carries: `\0asm` and `1`, little-endian,
/// as the binary format states them.
const WASM_MAGIC: &[u8] = &[0x00, 0x61, 0x73, 0x6d];
const WASM_VERSION: &[u8] = &[0x01, 0x00, 0x00, 0x00];

/// Bytes as a header clause spells them: two lowercase hexadecimal digits each, one space
/// between.
fn hex_words(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<Vec<String>>()
        .join(" ")
}

/// The failure a call answers with: the error CLASS the specification states for it, and the
/// text the engine itself gave for the failure.
fn refused(class: &str, message: &str) -> Json {
    json!({ "error": class, "message": message })
}

/// How a declared import or export's kind is named, in the spelling
/// `WebAssembly.Module.imports()` reports ("function", "memory", "table", "global").
fn extern_kind(declared: &::wasmi::ExternType) -> &'static str {
    match declared {
        ::wasmi::ExternType::Func(_) => "function",
        ::wasmi::ExternType::Global(_) => "global",
        ::wasmi::ExternType::Memory(_) => "memory",
        ::wasmi::ExternType::Table(_) => "table",
    }
}

/// The name of a value type, as a refusal names the type a value could not be converted to.
fn type_name(kind: &::wasmi::ValType) -> &'static str {
    match kind {
        ::wasmi::ValType::I32 => "i32",
        ::wasmi::ValType::I64 => "i64",
        ::wasmi::ValType::F32 => "f32",
        ::wasmi::ValType::F64 => "f64",
        _ => "reference",
    }
}

/// The zero of a value type, which is what an output slot holds before a call writes it.
fn wasm_zero(kind: &::wasmi::ValType) -> Val {
    match kind {
        ::wasmi::ValType::I64 => Val::I64(0),
        ::wasmi::ValType::F32 => Val::F32(0.0_f32.into()),
        ::wasmi::ValType::F64 => Val::F64(0.0_f64.into()),
        _ => Val::I32(0),
    }
}

/// The WebAssembly value of type `kind` the guest's `written` text names, or `None` for a
/// value that is no value of that type.
///
/// The text is how the guest renders the argument it was given: a number in the JavaScript
/// spelling of one, and a `bigint` in its own decimal spelling — which is what the
/// specification converts to an `i64` parameter, and the only thing it does
/// ("BigInt.asIntN"). An argument the call did not carry is the absent value, which converts
/// to the integer zero and to a floating-point NaN exactly as `ToNumber(undefined)` does.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn wasm_value(kind: &::wasmi::ValType, written: &str) -> Option<Val> {
    let absent = written.is_empty() || written == "undefined";
    match kind {
        ::wasmi::ValType::I32 => {
            let number = if absent {
                0.0
            } else {
                written.parse::<f64>().ok()?
            };
            Some(Val::I32(to_int32(number)))
        }
        ::wasmi::ValType::I64 => {
            if absent {
                return Some(Val::I64(0));
            }
            // An `i64` parameter takes a `bigint`, which the guest renders in decimal: the
            // conversion is modulo 2^64, as `BigInt.asIntN(64, …)` states it.
            let negative = written.starts_with('-');
            let digits = written.strip_prefix('-').unwrap_or(written);
            let magnitude = digits.parse::<u128>().ok()?;
            let wrapped = (magnitude % (1_u128 << 64)) as u64 as i64;
            Some(Val::I64(if negative {
                wrapped.wrapping_neg()
            } else {
                wrapped
            }))
        }
        ::wasmi::ValType::F32 => {
            let number = if absent {
                f64::NAN
            } else {
                written.parse::<f64>().ok()?
            };
            Some(Val::F32((number as f32).into()))
        }
        ::wasmi::ValType::F64 => {
            let number = if absent {
                f64::NAN
            } else {
                written.parse::<f64>().ok()?
            };
            Some(Val::F64(number.into()))
        }
        _ => None,
    }
}

/// `ToInt32(number)`, which is what an `i32` parameter takes any JavaScript number as:
/// truncated towards zero and then taken modulo 2^32.
fn to_int32(number: f64) -> i32 {
    if !number.is_finite() {
        return 0;
    }
    let truncated = number.trunc();
    let wrapped = truncated.rem_euclid(4_294_967_296.0);
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let unsigned = wrapped as u32;
    unsigned as i32
}

/// One WebAssembly value as the guest reads it: the type it is of, and its value in the
/// spelling the guest converts — a `bigint` for an `i64`, a number for the rest.
fn js_value(value: &Val) -> Json {
    match value {
        Val::I32(held) => json!({ "type": "i32", "value": held.to_string() }),
        Val::I64(held) => json!({ "type": "i64", "value": held.to_string() }),
        Val::F32(held) => json!({ "type": "f32", "value": f32::from(*held).to_string() }),
        Val::F64(held) => json!({ "type": "f64", "value": f64::from(*held).to_string() }),
        _ => json!({ "type": "externref", "value": "null" }),
    }
}

/// The engine ONE execution environment owns, held beside the host functions of that one
/// environment which serve its guest's `WebAssembly` namespace.
///
/// It is shared only WITHIN that environment — between those host functions, which is what the
/// reference count is for — and with nothing outside it: there is no engine any two
/// environments hold, because the only way to come by one is to BUILD one
/// ([`for_one_environment`]). That is what makes a handle safe to be an index: the lists it
/// indexes are this environment's own ([`Workshop`]), so a handle names a module or an instance
/// this environment's own guest code made and can name nothing another environment made.
pub(super) type OwnedWorkshop = Arc<Mutex<Workshop>>;

/// BUILD the engine of one execution environment. Each call stands up its own
/// [`Workshop`] — there is no engine to be had any other way, and none that outlives the
/// environment that built it.
#[must_use]
pub(super) fn for_one_environment() -> OwnedWorkshop {
    Arc::new(Mutex::new(Workshop::new()))
}

/// Answer a call made on `owned`, the engine of the environment serving the call, as the JSON
/// document the guest reads.
///
/// A poisoned lock is the one failure that is not the module's: it is answered as the engine
/// failure it is rather than as a refusal of the module.
fn answered(owned: &OwnedWorkshop, call: impl FnOnce(&mut Workshop) -> Json) -> String {
    let mut held = owned.lock().unwrap_or_else(PoisonError::into_inner);
    call(&mut held).to_string()
}

/// `WebAssembly.validate(bytes)`: whether the bytes are a module this engine compiles.
pub(super) fn validate(owned: &OwnedWorkshop, hex: &str) -> bool {
    let Ok(bytes) = ::hex::decode(hex) else {
        return false;
    };
    let held = owned.lock().unwrap_or_else(PoisonError::into_inner);
    held.validate(&bytes)
}

/// `new WebAssembly.Module(bytes)`: the compilation, as the guest reads it.
pub(super) fn compile(owned: &OwnedWorkshop, entry: &str, hex: &str) -> String {
    let Ok(bytes) = ::hex::decode(hex) else {
        return refused(
            "CompileError",
            &format!("WebAssembly.{entry}(): no bytes to compile"),
        )
        .to_string();
    };
    answered(owned, |workshop| workshop.compile(entry, &bytes))
}

/// `new WebAssembly.Instance(module)`: the instantiation, as the guest reads it.
pub(super) fn instantiate(owned: &OwnedWorkshop, handle: usize) -> String {
    answered(owned, |workshop| workshop.instantiate(handle))
}

/// One call of an exported function, as the guest reads what it computed.
pub(super) fn call(
    owned: &OwnedWorkshop,
    handle: usize,
    name: &str,
    args: Vec<String>,
) -> String {
    answered(owned, |workshop| workshop.call(handle, name, &args))
}

/// The value of an exported global.
pub(super) fn global(owned: &OwnedWorkshop, handle: usize, name: &str) -> String {
    answered(owned, |workshop| workshop.global(handle, name))
}

/// Set the value of an exported mutable global.
pub(super) fn set_global(
    owned: &OwnedWorkshop,
    handle: usize,
    name: &str,
    written: &str,
) -> String {
    answered(owned, |workshop| workshop.set_global(handle, name, written))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The smallest module that COMPUTES: one exported function adding its two `i32`
    /// parameters, assembled as the binary format states it (magic, version, the type,
    /// function, export and code sections).
    const ADD_MODULE: &[u8] = &[
        0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic and version
        0x01, 0x07, 0x01, 0x60, 0x02, 0x7f, 0x7f, 0x01, 0x7f, // type: (i32, i32) -> i32
        0x03, 0x02, 0x01, 0x00, // function 0 of that type
        0x07, 0x07, 0x01, 0x03, 0x61, 0x64, 0x64, 0x00, 0x00, // export "add" = function 0
        0x0a, 0x09, 0x01, 0x07, 0x00, 0x20, 0x00, 0x20, 0x01, 0x6a, 0x0b, // code: add
    ];

    /// A module whose exported function never returns: `(loop (br 0))`, which is what the
    /// interpreter's step budget is there to stop.
    const SPIN_MODULE: &[u8] = &[
        0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic and version
        0x01, 0x04, 0x01, 0x60, 0x00, 0x00, // type: () -> ()
        0x03, 0x02, 0x01, 0x00, // function 0 of that type
        0x07, 0x08, 0x01, 0x04, 0x73, 0x70, 0x69, 0x6e, 0x00, 0x00, // export "spin"
        0x0a, 0x09, 0x01, 0x07, 0x00, 0x03, 0x40, 0x0c, 0x00, 0x0b, 0x0b, // code: loop br 0
    ];

    /// A module whose exported function calls ITSELF without end, which is what the recursion
    /// depth is there to stop.
    const DEEP_MODULE: &[u8] = &[
        0x00, 0x61, 0x73, 0x6d, 0x01, 0x00, 0x00, 0x00, // magic and version
        0x01, 0x04, 0x01, 0x60, 0x00, 0x00, // type: () -> ()
        0x03, 0x02, 0x01, 0x00, // function 0 of that type
        0x07, 0x08, 0x01, 0x04, 0x64, 0x65, 0x65, 0x70, 0x00, 0x00, // export "deep"
        0x0a, 0x06, 0x01, 0x04, 0x00, 0x10, 0x00, 0x0b, // code: call 0
    ];

    /// The handle a compiled module answers, or a panic naming what it answered instead.
    fn compiled_handle(case: &str, engine: &OwnedWorkshop, bytes: &[u8]) -> usize {
        let answered: Json =
            ::serde_json::from_str(&compile(engine, "compile", &::hex::encode(bytes)))
                .expect("the compilation answers a JSON document");
        answered["handle"]
            .as_u64()
            .and_then(|held| usize::try_from(held).ok())
            .unwrap_or_else(|| panic!("case {case:?}: expected a compiled module, got {answered:?}"))
    }

    /// The handle a standing instance of `bytes` answers.
    fn standing_handle(case: &str, engine: &OwnedWorkshop, bytes: &[u8]) -> usize {
        let module = compiled_handle(case, engine, bytes);
        let answered: Json = ::serde_json::from_str(&instantiate(engine, module))
            .expect("the instantiation answers a JSON document");
        answered["handle"]
            .as_u64()
            .and_then(|held| usize::try_from(held).ok())
            .unwrap_or_else(|| panic!("case {case:?}: expected an instance, got {answered:?}"))
    }

    /// RULE: guest code runs under the interpreter's own bounds, so a module that would run
    /// forever is STOPPED and the call is answered with the trap rather than with a value —
    /// the step budget stops a loop that never ends, and the interpreter's own stack a
    /// function that calls itself without end.
    #[test]
    fn a_module_that_would_not_stop_is_stopped_by_the_interpreter() {
        // (case, the module, the function it exports)
        let rows: &[(&str, &[u8], &str)] = &[
            ("a loop that never ends", SPIN_MODULE, "spin"),
            ("a function that calls itself without end", DEEP_MODULE, "deep"),
        ];
        for (case, bytes, name) in rows {
            let engine = for_one_environment();
            let instance = standing_handle(case, &engine, bytes);
            let answered: Json =
                ::serde_json::from_str(&call(&engine, instance, name, Vec::new()))
                    .expect("a call answers a JSON document");
            assert_eq!(
                answered["error"],
                json!("RuntimeError"),
                "case {case:?}: expected the interpreter to stop the call, got {answered:?}"
            );
            assert!(
                answered["message"].as_str().is_some_and(|text| !text.is_empty()),
                "case {case:?}: expected the interpreter's own account of the trap, got \
                 {answered:?}"
            );
            // The bound is the CALL's, not the instance's: the same instance answers a later
            // call rather than being left spent.
            let again: Json = ::serde_json::from_str(&call(&engine, instance, name, Vec::new()))
                .expect("a call answers a JSON document");
            assert_eq!(
                again["error"],
                json!("RuntimeError"),
                "case {case:?}: expected the same bound to stop the next call, got {again:?}"
            );
        }
    }

    /// RULE: what one execution environment materialises for a run is bounded — the bytes one
    /// module may be compiled from, and how many modules and instances it may hold — so a
    /// handler that compiles or instantiates without end is refused rather than served.
    #[test]
    fn what_one_environment_holds_is_bounded() {
        let engine = for_one_environment();
        // A buffer past the bytes one module may be is refused before it is compiled, so
        // nothing of it reaches the compiler.
        let oversized: Json = ::serde_json::from_str(&compile(
            &engine,
            "compile",
            &::hex::encode(vec![0_u8; MAX_MODULE_BYTES + 1]),
        ))
        .expect("the compilation answers a JSON document");
        assert_eq!(
            oversized["error"],
            json!("CompileError"),
            "expected a buffer past the module ceiling to be refused, got {oversized:?}"
        );

        // Every module up to the ceiling compiles, and the one past it is refused.
        for index in 0..MAX_MODULES {
            let case = format!("module {index}");
            let _ = compiled_handle(&case, &engine, ADD_MODULE);
        }
        let past: Json =
            ::serde_json::from_str(&compile(&engine, "compile", &::hex::encode(ADD_MODULE)))
                .expect("the compilation answers a JSON document");
        assert_eq!(
            past["error"],
            json!("CompileError"),
            "expected the module past the ceiling to be refused, got {past:?}"
        );

        // The same for the instances the environment stands up.
        for index in 0..MAX_INSTANCES {
            let answered: Json = ::serde_json::from_str(&instantiate(&engine, 0))
                .expect("the instantiation answers a JSON document");
            assert!(
                answered["handle"].is_number(),
                "instance {index}: expected an instance inside the ceiling, got {answered:?}"
            );
        }
        let crowded: Json = ::serde_json::from_str(&instantiate(&engine, 0))
            .expect("the instantiation answers a JSON document");
        assert_eq!(
            crowded["error"],
            json!("LinkError"),
            "expected the instance past the ceiling to be refused, got {crowded:?}"
        );
    }

    /// RULE: a module this engine compiles instantiates and its exported function COMPUTES
    /// what the module says — the answer comes out of the interpreter, so a row's result is
    /// the arithmetic the module's own body performs over the arguments the call carried.
    ///
    /// The rows span what the conversion generalises over: both signs, zero, the bounds of
    /// the type the module's parameters are of, and a pair whose sum wraps that type.
    #[test]
    fn an_exported_function_computes_over_the_arguments_a_call_carries() {
        let engine = for_one_environment();
        let compiled: Json =
            ::serde_json::from_str(&compile(&engine, "compile", &::hex::encode(ADD_MODULE)))
                .expect("the compilation answers a JSON document");
        let handle = compiled["handle"]
            .as_u64()
            .expect("a compiled module answers its handle");
        assert_eq!(
            compiled["exports"],
            json!([{ "name": "add", "kind": "function" }]),
            "expected the module's own export to be reported, got {:?}",
            compiled["exports"]
        );
        let standing: Json = ::serde_json::from_str(&instantiate(
            &engine,
            usize::try_from(handle).expect("the handle fits a machine word"),
        ))
        .expect("the instantiation answers a JSON document");
        let instance = standing["handle"]
            .as_u64()
            .and_then(|held| usize::try_from(held).ok())
            .expect("an instance answers its handle");

        // (case, the two arguments as the guest renders them, the sum the module computes)
        let rows: &[(&str, [&str; 2], i64)] = &[
            ("two positives", ["2", "3"], 5),
            ("zero and zero", ["0", "0"], 0),
            ("a negative and a positive", ["-7", "4"], -3),
            ("at the type's maximum", ["2147483647", "0"], 2_147_483_647),
            ("at the type's minimum", ["-2147483648", "0"], -2_147_483_648),
            // The addition is modulo 2^32 and the result is read as a signed value, which
            // is what the instruction's own wrapping is.
            ("a sum that wraps the type", ["2147483647", "1"], -2_147_483_648),
        ];
        for (case, args, sum) in rows {
            let answered: Json = ::serde_json::from_str(&call(
                &engine,
                instance,
                "add",
                args.iter().map(|arg| (*arg).to_string()).collect(),
            ))
            .expect("a call answers a JSON document");
            assert_eq!(
                answered["values"],
                json!([{ "type": "i32", "value": sum.to_string() }]),
                "case {case:?}: expected the module's own sum {sum}, got {answered:?}"
            );
        }
    }

    /// RULE: bytes that are no module are refused as a COMPILE failure naming the call that
    /// refused them, and nothing is held for them; bytes that are one validate.
    ///
    /// The rows span the ways a buffer is not a module: the wrong magic word, a truncated
    /// header, an unknown version and no bytes at all — beside the module above, which is. The
    /// two header rows carry the clause the engine of a managed runtime words for them, which
    /// states what was expected, what was found and where.
    #[test]
    fn bytes_that_are_no_module_are_a_compile_failure() {
        let engine = for_one_environment();
        // (case, the bytes, the whole clause after the call's name, or `None` for a module)
        let rows: Vec<(&str, Vec<u8>, Option<&str>)> = vec![
            ("the module itself", ADD_MODULE.to_vec(), None),
            (
                "a bad magic word",
                vec![0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00],
                Some("expected magic word 00 61 73 6d, found 00 00 00 00 @+0"),
            ),
            (
                "an unknown version",
                vec![0x00, 0x61, 0x73, 0x6d, 0x09, 0x00, 0x00, 0x00],
                Some("expected version 01 00 00 00, found 09 00 00 00 @+4"),
            ),
            // A header the buffer falls off the end of is the compiler's own account.
            ("a truncated header", vec![0x00, 0x61, 0x73], Some("")),
            ("no bytes at all", Vec::new(), Some("")),
        ];
        for (case, bytes, clause) in rows {
            let hex = ::hex::encode(&bytes);
            assert_eq!(
                validate(&engine, &hex),
                clause.is_none(),
                "case {case:?}: expected validate to answer {}",
                clause.is_none()
            );
            let answered: Json = ::serde_json::from_str(&compile(&engine, "compile", &hex))
                .expect("the compilation answers a JSON document");
            let Some(clause) = clause else {
                assert!(
                    answered["handle"].is_number(),
                    "case {case:?}: expected a compiled module, got {answered:?}"
                );
                continue;
            };
            assert_eq!(
                answered["error"],
                json!("CompileError"),
                "case {case:?}: expected a CompileError, got {answered:?}"
            );
            let worded = answered["message"].as_str().unwrap_or_default();
            assert!(
                worded.starts_with("WebAssembly.compile(): "),
                "case {case:?}: expected the failure to name the call that refused the bytes, \
                 got {worded:?}"
            );
            if clause.is_empty() {
                assert!(
                    worded.len() > "WebAssembly.compile(): ".len(),
                    "case {case:?}: expected the compiler's own account of the failure, got \
                     {worded:?}"
                );
                continue;
            }
            assert_eq!(
                worded,
                format!("WebAssembly.compile(): {clause}"),
                "case {case:?}: expected the engine's own clause for the header"
            );
        }
    }

    /// RULE: a handle names a module or an instance of the environment that MADE it and of no
    /// other — the lists it indexes belong to one [`Workshop`], and an environment comes by a
    /// workshop only by building its own ([`for_one_environment`]) — so the handles one
    /// environment's guest code holds reach nothing another environment compiled or stood up.
    ///
    /// That is what keeps a raw handle safe to take from guest code: the rows below are the
    /// operations a handle is taken by, each driven on a SECOND environment with the handles a
    /// first one answered, and each must report the handle as naming nothing.
    #[test]
    fn a_handle_of_one_environment_names_nothing_in_another() {
        let case = "a handle made in another environment";
        let made_in = for_one_environment();
        let module = compiled_handle(case, &made_in, ADD_MODULE);
        let instance = standing_handle(case, &made_in, ADD_MODULE);

        // A second environment, which has compiled and stood up nothing of its own.
        let other = for_one_environment();
        // (the operation, what it answered on the other environment)
        let answers: &[(&str, String)] = &[
            ("instantiate", instantiate(&other, module)),
            ("call", call(&other, instance, "add", vec!["1".to_string(), "2".to_string()])),
            ("global", global(&other, instance, "counter")),
            ("set_global", set_global(&other, instance, "counter", "7")),
        ];
        for (operation, answered) in answers {
            let answered: Json = ::serde_json::from_str(answered)
                .expect("the operation answers a JSON document");
            assert!(
                answered["error"].is_string(),
                "case {case:?}: expected {operation} to report the handle as naming nothing of \
                 this environment, got {answered:?}"
            );
            assert!(
                answered["value"].is_null() && answered["result"].is_null(),
                "case {case:?}: expected {operation} to answer no value of another \
                 environment's instance, got {answered:?}"
            );
        }

        // And the environment that made them still answers for them, so the rows above report
        // the OWNERSHIP of a handle rather than a handle that names nothing anywhere.
        let own: Json = ::serde_json::from_str(&call(
            &made_in,
            instance,
            "add",
            vec!["1".to_string(), "2".to_string()],
        ))
        .expect("a call answers a JSON document");
        assert!(
            own["error"].is_null(),
            "case {case:?}: expected the environment that made the instance to answer for it, \
             got {own:?}"
        );
    }
}
