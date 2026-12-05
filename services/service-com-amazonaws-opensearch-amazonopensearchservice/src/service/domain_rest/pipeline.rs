// SPDX-License-Identifier: CC0-1.0

//! The INGEST PIPELINE engine of a domain's data plane: what a pipeline's processors are,
//! and what they do to a document.
//!
//! "An ingest pipeline is a sequence of processors that are applied to documents as they
//! are ingested into an index": a pipeline is DECLARED through the cluster's pipeline API
//! and RUN on a document's source — by a write that names the pipeline, and by the simulate
//! API, which "executes a pipeline against a set of documents provided in the body" and so
//! answers exactly what a write through that pipeline would store.
//!
//! One reading of a pipeline serves both: [`parse`] validates the declaration a client
//! wrote and answers the processors it declares, and [`Processor::apply`] runs ONE of them
//! over a source. The simulate API runs them one at a time so it can report each step, and a
//! write runs them in order over the document it is about to store, so neither can predict
//! something the other would not do.
//!
//! The processors served are the ones this engine can carry out over a JSON source — `set`,
//! `rename`, `remove`, `convert`, `lowercase`, `uppercase`, `trim` and `script`. A declaration
//! naming any other type is REFUSED when the pipeline is written, with the engine's own
//! sentence for a processor type it does not register, rather than stored and silently
//! skipped: a pipeline that is accepted is a pipeline that runs whole.
//!
//! # The `script` processor's source is EXECUTED
//!
//! `script` "runs an inline or stored script on incoming documents": the script is handed the
//! document under `ctx` and MUTATES it, so what the processor leaves is the document the
//! script left. Nothing here reads the script's text — it is compiled by the bounded engine
//! embedded in this process ([`crate::state::scripting`]) and run over the document — so a
//! derived field is what the caller's own source computed and a source this cluster cannot
//! compile is refused where the engine refuses one: when the pipeline is DECLARED, since that
//! is where its processors are read.
//!
//! One [`Run`] is one REQUEST's engine ([`Run::ran`]): every script of that request is
//! compiled into it once and run in it, so the ceilings the engine applies — its wall clock,
//! its step budget and its memory — bound the whole request however many documents it carries
//! and however many pipelines it names.

use std::collections::BTreeMap;

use serde_json::{json, Map, Value};

use crate::state::scripting::{Budget, Program, Ran, BINDINGS};

/// Why a pipeline could not be declared, or could not be run over a document: the engine's
/// own error type and the sentence it states.
#[derive(Debug, Clone)]
pub struct ProcessorError {
    /// The engine's error type.
    pub error_type: &'static str,
    /// The reason, as the engine words it.
    pub reason: String,
}

/// The engine's error type for a pipeline declaration it will not read, and the one for a
/// processor that cannot act on the document it was given — each the crate's ONE spelling of
/// that engine error type, reached rather than restated so two sites cannot drift apart.
use super::PARSE_EXCEPTION;
use crate::state::ingest::ILLEGAL_ARGUMENT_EXCEPTION;

/// The most processors one pipeline may declare.
///
/// The emulator's OWN bound on the work one write does: every processor runs on every
/// document the pipeline is named for, so the chain is bounded rather than unbounded.
pub const MAX_PROCESSORS: usize = 100;

/// The most segments one field path may name — `a.b.c` names three.
///
/// A path is walked, never recursed on, and this bounds how far one walk goes.
pub const MAX_FIELD_DEPTH: usize = 20;

/// One processor of a pipeline, as [`parse`] validated it.
#[derive(Debug, Clone)]
pub struct Processor {
    /// The processor type's own name, which the simulate API reports each step under.
    kind: &'static str,
    action: Action,
}

/// What a processor DOES, with the options its type declares.
#[derive(Debug, Clone)]
enum Action {
    /// `set`: "sets one field and associates it with the specified value".
    Set {
        field: String,
        value: Value,
        /// `override`: whether an existing value is replaced. Default true.
        replaces: bool,
    },
    /// `rename`: "renames an existing field".
    Rename {
        field: String,
        target_field: String,
        ignore_missing: bool,
    },
    /// `remove`: "removes existing fields".
    Remove {
        fields: Vec<String>,
        ignore_missing: bool,
    },
    /// `lowercase`, `uppercase` and `trim`: each rewrites one field's STRING value.
    Text {
        field: String,
        target_field: String,
        ignore_missing: bool,
        change: TextChange,
    },
    /// `convert`: "converts a field in the currently ingested document to a different
    /// type, such as converting a string to an integer".
    Convert {
        field: String,
        target_field: String,
        ignore_missing: bool,
        to: ConvertType,
    },
    /// `script`: "runs an inline or stored script on incoming documents". The script is run
    /// over the document under `ctx` and what it leaves is what the processor leaves.
    Script {
        /// The caller's own source, held as it was written and handed to the engine
        /// unchanged — never read.
        script: String,
        /// The `params` the declaration put in the script's scope.
        params: Value,
    },
}

/// The type a `convert` processor converts a field's value to.
///
/// The catalog is the processor's own `type` option — "integer, long, float, double, string,
/// boolean and auto" ([`CONVERT_TYPES`]) — and a value outside it names no conversion this
/// processor performs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvertType {
    Integer,
    Long,
    Float,
    Double,
    String,
    Boolean,
    /// `auto`: "attempts to automatically convert the field value to the closest
    /// non-string type", leaving a value no other type reads as the string it is.
    Auto,
}

/// The conversions a `convert` processor performs, each under the name its `type` option
/// states it as.
const CONVERT_TYPES: [(&str, ConvertType); 7] = [
    ("integer", ConvertType::Integer),
    ("long", ConvertType::Long),
    ("float", ConvertType::Float),
    ("double", ConvertType::Double),
    ("string", ConvertType::String),
    ("boolean", ConvertType::Boolean),
    ("auto", ConvertType::Auto),
];

/// Which rewriting of a string a text processor performs.
#[derive(Debug, Clone, Copy)]
enum TextChange {
    Lower,
    Upper,
    Trim,
}

/// The processor types this engine registers, each with the rewriting it performs.
const TEXT_PROCESSORS: [(&str, TextChange); 3] = [
    ("lowercase", TextChange::Lower),
    ("uppercase", TextChange::Upper),
    ("trim", TextChange::Trim),
];

/// The processor type whose source this cluster EXECUTES, and the members its declaration
/// names.
const SCRIPT: &str = "script";
const SOURCE: &str = "source";
const LANG: &str = "lang";
const PARAMS: &str = "params";
const ID: &str = "id";

/// The language this cluster's script engine registers, which is also the one a script that
/// names no language is read as: "Painless is the default language for scripts". The one
/// spelling of it this crate holds, so the two surfaces that run a script cannot disagree
/// about which language they register.
const PAINLESS_LANG: &str = crate::state::alerting::PAINLESS_LANG;

/// The name the document is in scope under inside a script: "the ingest document is
/// accessible through the `ctx` variable".
const CTX: &str = "ctx";

/// What a stop of this request's script budget calls the scripts it stopped.
const SUBJECT: &str = "the ingest scripts of this request";

/// The engine's error type for a script that could not be compiled or raised while running,
/// and the two reasons it carries for the two — the same pair every surface of this crate
/// that runs a caller's script reports.
const SCRIPT_EXCEPTION: &str = "script_exception";
const COMPILE_ERROR: &str = "compile error";
const RUNTIME_ERROR: &str = "runtime error";

/// ONE REQUEST's ingest-script engine: the scripts its pipelines declare, compiled once, and
/// the budget every one of them is run under.
///
/// Held per request rather than per pipeline application, so a bulk load naming a pipeline on
/// every item compiles each script once and spends ONE budget over the whole request — the
/// work a request's scripts can do together is bounded whatever the body carries. The engine
/// is stood up on the FIRST script a request meets, so a request whose pipelines declare none
/// stands up none.
#[derive(Debug, Default)]
pub struct Run {
    /// This request's engine and what its scripts may spend in it; `None` until a script
    /// needs one.
    budget: Option<Budget>,
    /// The compiled programs of this request, keyed by the source they were compiled from —
    /// so one source is compiled once however many processors and documents reach it.
    compiled: BTreeMap<String, Program>,
}

impl Run {
    /// The engine one request's ingest scripts share.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Compile `script` into this request's engine, or answer the refusal the engine gives a
    /// source it cannot compile.
    ///
    /// Compiling RUNS the caller's own source through the engine's parser, so it happens off
    /// the async worker serving the request, as every other step that performs caller source
    /// does.
    fn compile(&mut self, script: &str) -> Result<(), ProcessorError> {
        if self.compiled.contains_key(script) {
            return Ok(());
        }
        let budget = self
            .budget
            .get_or_insert_with(|| Budget::for_one_request(SUBJECT));
        let compiled = super::monitor_run::off_the_async_worker(|| {
            Program::compiled(budget, &prelude(), &answering_the_document(script))
        });
        match compiled {
            Ok(program) => {
                self.compiled.insert(script.to_string(), program);
                Ok(())
            }
            Err(Ran::Raised(_)) => Err(ProcessorError {
                error_type: SCRIPT_EXCEPTION,
                reason: COMPILE_ERROR.to_string(),
            }),
            Err(Ran::Stopped(reason)) => Err(ProcessorError {
                error_type: ILLEGAL_ARGUMENT_EXCEPTION,
                reason,
            }),
            // A compile answers no value, so this cannot be reached; it is reported as the
            // engine being unable to compile rather than as a document.
            Err(Ran::Produced(_)) => Err(ProcessorError {
                error_type: SCRIPT_EXCEPTION,
                reason: COMPILE_ERROR.to_string(),
            }),
        }
    }

    /// Run `script` over `document` with `params` in scope, and answer the DOCUMENT the
    /// script left.
    ///
    /// The program is the one [`Self::compile`] put in this request's engine; a script that
    /// has not been compiled yet — a pipeline stored before this request began — is compiled
    /// here first.
    fn ran(
        &mut self,
        script: &str,
        document: &Value,
        params: &Value,
    ) -> Result<Value, ProcessorError> {
        self.compile(script)?;
        let budget = self.budget.as_ref().ok_or_else(|| ProcessorError {
            error_type: SCRIPT_EXCEPTION,
            reason: COMPILE_ERROR.to_string(),
        })?;
        let program = self.compiled.get(script).ok_or_else(|| ProcessorError {
            error_type: SCRIPT_EXCEPTION,
            reason: COMPILE_ERROR.to_string(),
        })?;
        let bindings = json!({ CTX: document, PARAMS: params });
        let ran = super::monitor_run::off_the_async_worker(|| program.ran(budget, &bindings));
        match ran {
            // The value the run produced IS the document the script left, since that is what
            // the host asks it for ([`answering_the_document`]).
            Ran::Produced(left) if left.is_object() => Ok(left),
            // A script that replaced `ctx` with something that is not a document left no
            // document to store, which is the argument failure it is.
            Ran::Produced(_) => Err(ProcessorError {
                error_type: ILLEGAL_ARGUMENT_EXCEPTION,
                reason: format!("field [{CTX}] must hold the document the script leaves"),
            }),
            Ran::Raised(_) => Err(ProcessorError {
                error_type: SCRIPT_EXCEPTION,
                reason: RUNTIME_ERROR.to_string(),
            }),
            Ran::Stopped(reason) => Err(ProcessorError {
                error_type: ILLEGAL_ARGUMENT_EXCEPTION,
                reason,
            }),
        }
    }
}

/// The host's own JS every ingest script is compiled with in front of it: what `ctx` and
/// `params` ARE inside a script, read out of the bindings object the engine hands each run.
fn prelude() -> String {
    format!("const {CTX} = {BINDINGS}.{CTX}; const {PARAMS} = {BINDINGS}.{PARAMS};")
}

/// The caller's own source as an expression that answers the document it left.
///
/// An ingest script changes the document in `ctx` rather than producing a value, so the host
/// runs the source and then asks for `ctx`: the caller's source is handed to the engine
/// unchanged, inside a function of no arguments that closes over the same `ctx`, and the value
/// the run produces is the document that source left behind.
fn answering_the_document(script: &str) -> String {
    format!("(function () {{\n{script}\n}})(), {CTX}")
}

/// The processors a pipeline's `processors` list declares, or the engine's refusal of the
/// declaration.
///
/// A pipeline declaring no `processors` at all declares none, which is a pipeline that
/// changes nothing — the engine takes it. Anything else about the list that is not a list of
/// single-entry objects is a declaration the engine will not read.
///
/// `run` is the REQUEST's script engine: a `script` processor's source is COMPILED here,
/// because that is where the engine compiles it — when the pipeline is read — so a source
/// this cluster cannot compile refuses the declaration rather than a later write.
pub fn parse(pipeline: &Value, run: &mut Run) -> Result<Vec<Processor>, ProcessorError> {
    let declared = match pipeline.get("processors") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(declared)) => declared,
        Some(_) => {
            return Err(ProcessorError {
                error_type: PARSE_EXCEPTION,
                reason: "[processors] property isn't a list, but of type [object]".to_string(),
            })
        }
    };
    if declared.len() > MAX_PROCESSORS {
        return Err(ProcessorError {
            error_type: PARSE_EXCEPTION,
            reason: format!(
                "[processors] declares {} processors, past the maximum of {MAX_PROCESSORS} this \
                 cluster runs in one pipeline",
                declared.len()
            ),
        });
    }
    let processors: Vec<Processor> = declared
        .iter()
        .map(one)
        .collect::<Result<Vec<Processor>, ProcessorError>>()?;
    for processor in &processors {
        if let Action::Script { script, .. } = &processor.action {
            run.compile(script)?;
        }
    }
    Ok(processors)
}

/// One processor of the list.
fn one(declared: &Value) -> Result<Processor, ProcessorError> {
    let Some(entry) = declared.as_object() else {
        return Err(ProcessorError {
            error_type: PARSE_EXCEPTION,
            reason: "[processors] each processor must be an object naming its type".to_string(),
        });
    };
    let mut entries = entry.iter();
    let (Some((kind, options)), None) = (entries.next(), entries.next()) else {
        return Err(ProcessorError {
            error_type: PARSE_EXCEPTION,
            reason: "[processors] each processor must name exactly one type".to_string(),
        });
    };
    let empty = Map::new();
    let options = options.as_object().unwrap_or(&empty);
    if let Some((name, change)) = TEXT_PROCESSORS
        .iter()
        .find(|(name, _)| *name == kind.as_str())
    {
        let field = required_text(options, "field")?;
        let target_field = options
            .get("target_field")
            .and_then(Value::as_str)
            .unwrap_or(&field)
            .to_string();
        return Ok(Processor {
            kind: name,
            action: Action::Text {
                field,
                target_field,
                ignore_missing: flag(options, "ignore_missing", false),
                change: *change,
            },
        });
    }
    match kind.as_str() {
        "convert" => {
            let field = required_text(options, "field")?;
            let named = required_text(options, "type")?;
            let Some((_, to)) = CONVERT_TYPES
                .iter()
                .find(|(name, _)| *name == named.as_str())
            else {
                return Err(ProcessorError {
                    error_type: PARSE_EXCEPTION,
                    reason: format!("[type] type [{named}] not supported, cannot convert field."),
                });
            };
            let target_field = options
                .get("target_field")
                .and_then(Value::as_str)
                .unwrap_or(&field)
                .to_string();
            Ok(Processor {
                kind: "convert",
                action: Action::Convert {
                    field,
                    target_field,
                    ignore_missing: flag(options, "ignore_missing", false),
                    to: *to,
                },
            })
        }
        "set" => Ok(Processor {
            kind: "set",
            action: Action::Set {
                field: required_text(options, "field")?,
                value: options
                    .get("value")
                    .cloned()
                    .ok_or_else(|| missing("value"))?,
                replaces: flag(options, "override", true),
            },
        }),
        "rename" => Ok(Processor {
            kind: "rename",
            action: Action::Rename {
                field: required_text(options, "field")?,
                target_field: required_text(options, "target_field")?,
                ignore_missing: flag(options, "ignore_missing", false),
            },
        }),
        SCRIPT => {
            // "lang: the script language" — the cluster registers one engine, so a script
            // naming another language is one no engine of this cluster can compile, and a
            // script naming none is read in the default language.
            let lang = options.get(LANG).and_then(Value::as_str).unwrap_or(PAINLESS_LANG);
            if lang != PAINLESS_LANG {
                return Err(ProcessorError {
                    error_type: ILLEGAL_ARGUMENT_EXCEPTION,
                    reason: format!("script_lang not supported [{lang}]"),
                });
            }
            // "id: the ID of a stored script": this cluster stores no script, so a
            // declaration naming one names a script its cluster state does not hold.
            if let Some(id) = options.get(ID).and_then(Value::as_str) {
                return Err(ProcessorError {
                    error_type: ILLEGAL_ARGUMENT_EXCEPTION,
                    reason: format!(
                        "unable to find script [{id}] using lang [{lang}] in cluster state"
                    ),
                });
            }
            Ok(Processor {
                kind: SCRIPT,
                action: Action::Script {
                    script: required_text(options, SOURCE)?,
                    params: options.get(PARAMS).cloned().unwrap_or(Value::Null),
                },
            })
        }
        "remove" => {
            // "field: Fields to be removed" — one name or a list of them.
            let fields = match options.get("field") {
                Some(Value::String(field)) => vec![field.clone()],
                Some(Value::Array(fields)) => fields
                    .iter()
                    .map(|field| {
                        field
                            .as_str()
                            .map(str::to_string)
                            .ok_or_else(|| missing("field"))
                    })
                    .collect::<Result<Vec<String>, ProcessorError>>()?,
                _ => return Err(missing("field")),
            };
            Ok(Processor {
                kind: "remove",
                action: Action::Remove {
                    fields,
                    ignore_missing: flag(options, "ignore_missing", false),
                },
            })
        }
        other => Err(ProcessorError {
            error_type: PARSE_EXCEPTION,
            reason: format!("No processor type exists with name [{other}]"),
        }),
    }
}

/// One required string option of a processor.
fn required_text(options: &Map<String, Value>, name: &str) -> Result<String, ProcessorError> {
    options
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| missing(name))
}

/// The engine's sentence for a processor option its type requires and the declaration does
/// not carry.
fn missing(name: &str) -> ProcessorError {
    ProcessorError {
        error_type: PARSE_EXCEPTION,
        reason: format!("[{name}] required property is missing"),
    }
}

/// A boolean option, defaulting the way the processor's own documentation does.
fn flag(options: &Map<String, Value>, name: &str, default: bool) -> bool {
    match options.get(name) {
        Some(Value::Bool(value)) => *value,
        Some(Value::String(value)) => value == "true",
        _ => default,
    }
}

impl Processor {
    /// The processor type's own name — what the simulate API reports each step under.
    #[must_use]
    pub fn kind(&self) -> &'static str {
        self.kind
    }

    /// Run this processor over `source`, or answer the engine's refusal of the document.
    ///
    /// `run` is the REQUEST's script engine, which a `script` processor's source is run in and
    /// which every other processor leaves untouched.
    pub fn apply(&self, source: &mut Value, run: &mut Run) -> Result<(), ProcessorError> {
        match &self.action {
            Action::Set {
                field,
                value,
                replaces,
            } => {
                if *replaces || read_path(source, field).is_none() {
                    write_path(source, field, value.clone())?;
                }
                Ok(())
            }
            Action::Rename {
                field,
                target_field,
                ignore_missing,
            } => {
                let Some(value) = read_path(source, field).cloned() else {
                    return self.absent(field, *ignore_missing);
                };
                write_path(source, target_field, value)?;
                remove_path(source, field);
                Ok(())
            }
            Action::Remove {
                fields,
                ignore_missing,
            } => {
                for field in fields {
                    if read_path(source, field).is_none() {
                        self.absent(field, *ignore_missing)?;
                        continue;
                    }
                    remove_path(source, field);
                }
                Ok(())
            }
            Action::Text {
                field,
                target_field,
                ignore_missing,
                change,
            } => {
                let Some(value) = read_path(source, field).cloned() else {
                    return self.absent(field, *ignore_missing);
                };
                let Some(text) = value.as_str() else {
                    return Err(ProcessorError {
                        error_type: ILLEGAL_ARGUMENT_EXCEPTION,
                        reason: format!(
                            "field [{field}] of type [{}] cannot be cast to a string",
                            json_type(&value)
                        ),
                    });
                };
                let rewritten = match change {
                    TextChange::Lower => text.to_lowercase(),
                    TextChange::Upper => text.to_uppercase(),
                    TextChange::Trim => text.trim().to_string(),
                };
                write_path(source, target_field, Value::String(rewritten))
            }
            Action::Convert {
                field,
                target_field,
                ignore_missing,
                to,
            } => {
                let Some(value) = read_path(source, field).cloned() else {
                    return self.absent(field, *ignore_missing);
                };
                // "If the field value is an array, all members will be converted": the
                // conversion is of the VALUES the field holds, so a field holding several
                // holds the same number afterwards, each converted on its own.
                let converted = match value {
                    Value::Array(held) => Value::Array(
                        held.into_iter()
                            .map(|element| convert(&element, *to))
                            .collect::<Result<Vec<Value>, ProcessorError>>()?,
                    ),
                    one => convert(&one, *to)?,
                };
                write_path(source, target_field, converted)
            }
            // The script is RUN over the document and what it left is the document: a derived
            // field is what the caller's own source computed over the values the document
            // carried, not something read off its text.
            Action::Script { script, params } => {
                *source = run.ran(script, source, params)?;
                Ok(())
            }
        }
    }

    /// What a processor does about a field the document does not carry: nothing when it was
    /// declared `ignore_missing`, and the engine's refusal otherwise.
    fn absent(&self, field: &str, ignore_missing: bool) -> Result<(), ProcessorError> {
        if ignore_missing {
            return Ok(());
        }
        Err(ProcessorError {
            error_type: ILLEGAL_ARGUMENT_EXCEPTION,
            reason: format!("field [{field}] doesn't exist"),
        })
    }
}

/// The value `value` converted to `to`, or the engine's refusal of a value that type reads
/// nothing from.
///
/// Every conversion is read off the value's own TEXT, which is what the processor converts: a
/// number written as a string and one written as a number convert alike, and a text no number
/// can be read from is refused rather than quietly stored as something else.
fn convert(value: &Value, to: ConvertType) -> Result<Value, ProcessorError> {
    let text = convert_text(value);
    match to {
        ConvertType::Integer => text
            .parse::<i32>()
            .map(Value::from)
            .map_err(|_| unconvertible(&text, "integer")),
        ConvertType::Long => text
            .parse::<i64>()
            .map(Value::from)
            .map_err(|_| unconvertible(&text, "long")),
        ConvertType::Float => text
            .parse::<f32>()
            .ok()
            .and_then(|number| ::serde_json::Number::from_f64(f64::from(number)))
            .map(Value::Number)
            .ok_or_else(|| unconvertible(&text, "float")),
        ConvertType::Double => text
            .parse::<f64>()
            .ok()
            .and_then(::serde_json::Number::from_f64)
            .map(Value::Number)
            .ok_or_else(|| unconvertible(&text, "double")),
        ConvertType::String => Ok(Value::String(text)),
        ConvertType::Boolean => boolean(&text).ok_or_else(|| ProcessorError {
            error_type: ILLEGAL_ARGUMENT_EXCEPTION,
            reason: format!("[{text}] is not a boolean value, cannot convert to boolean"),
        }),
        // "auto: attempts to automatically convert the field value to the closest
        // non-string type": a value that is not text already HAS a type, and a text is read
        // as the first of the types below it states, falling back to the text itself.
        ConvertType::Auto => {
            if !value.is_string() {
                return Ok(value.clone());
            }
            for narrower in [
                ConvertType::Boolean,
                ConvertType::Integer,
                ConvertType::Long,
                ConvertType::Float,
                ConvertType::Double,
            ] {
                if let Ok(converted) = convert(value, narrower) {
                    return Ok(converted);
                }
            }
            Ok(value.clone())
        }
    }
}

/// The TEXT a conversion is read off: the string a text field holds, and the JSON spelling of
/// anything else.
fn convert_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// The boolean `text` states, and `None` for a text that states neither — the two words the
/// processor reads a boolean from, in either case.
fn boolean(text: &str) -> Option<Value> {
    if text.eq_ignore_ascii_case("true") {
        return Some(Value::Bool(true));
    }
    if text.eq_ignore_ascii_case("false") {
        return Some(Value::Bool(false));
    }
    None
}

/// The engine's refusal of a value the named type reads nothing from.
fn unconvertible(text: &str, to: &str) -> ProcessorError {
    ProcessorError {
        error_type: ILLEGAL_ARGUMENT_EXCEPTION,
        reason: format!("unable to convert [{text}] to {to}"),
    }
}

/// A value's JSON type, as a refusal names it.
fn json_type(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// The segments of a field path: `a.b` names the member `b` of the object under `a`.
///
/// Bounded at [`MAX_FIELD_DEPTH`], so a path a caller wrote cannot make one walk unbounded;
/// a longer path resolves to nothing, which is a field the document does not carry.
fn segments(field: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = field.split('.').filter(|part| !part.is_empty()).collect();
    (!parts.is_empty() && parts.len() <= MAX_FIELD_DEPTH).then_some(parts)
}

/// The value at `field`, or `None` when the document carries nothing there.
fn read_path<'s>(source: &'s Value, field: &str) -> Option<&'s Value> {
    let mut at = source;
    for segment in segments(field)? {
        at = at.as_object()?.get(segment)?;
    }
    Some(at)
}

/// Write `value` at `field`, creating the objects on the way to it.
///
/// A path whose prefix is held by something that is NOT an object cannot be written through,
/// which is the engine's own refusal rather than a value quietly replaced.
fn write_path(source: &mut Value, field: &str, value: Value) -> Result<(), ProcessorError> {
    let Some(parts) = segments(field) else {
        return Err(ProcessorError {
            error_type: ILLEGAL_ARGUMENT_EXCEPTION,
            reason: format!("field path [{field}] is not a path this cluster writes"),
        });
    };
    let mut at = source;
    for segment in &parts[..parts.len() - 1] {
        if !at.is_object() {
            return Err(not_an_object(field));
        }
        at = at
            .as_object_mut()
            .ok_or_else(|| not_an_object(field))?
            .entry((*segment).to_string())
            .or_insert_with(|| Value::Object(Map::new()));
    }
    let last = parts[parts.len() - 1].to_string();
    at.as_object_mut()
        .ok_or_else(|| not_an_object(field))?
        .insert(last, value);
    Ok(())
}

/// The engine's refusal of a path that runs through a value holding no members.
fn not_an_object(field: &str) -> ProcessorError {
    ProcessorError {
        error_type: ILLEGAL_ARGUMENT_EXCEPTION,
        reason: format!("cannot set [{field}]: a value on its path is not an object"),
    }
}

/// Remove whatever the document carries at `field`.
fn remove_path(source: &mut Value, field: &str) {
    let Some(parts) = segments(field) else {
        return;
    };
    let mut at = source;
    for segment in &parts[..parts.len() - 1] {
        let Some(next) = at.as_object_mut().and_then(|held| held.get_mut(*segment)) else {
            return;
        };
        at = next;
    }
    if let Some(held) = at.as_object_mut() {
        held.remove(parts[parts.len() - 1]);
    }
}
