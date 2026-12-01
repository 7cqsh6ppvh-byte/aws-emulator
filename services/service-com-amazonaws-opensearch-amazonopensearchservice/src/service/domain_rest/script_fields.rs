// SPDX-License-Identifier: CC0-1.0

//! The `script_fields` section of a `_search` body: the values a request asks each hit to be
//! answered with BESIDE its source, each computed by the script the request wrote.
//!
//! The rule this module serves:
//!
//! > a search whose body declares `script_fields` answers EVERY hit of the page it is answered
//! > with a `fields` object keyed by each name that section declares, whose value is the ARRAY
//! > of values that name's script produced for THAT hit — computed from the per-document values
//! > the hit's own index holds, and independent of what else the body asks for: a `_source`
//! > the request narrowed is still narrowed, the order and the page it asked for still decide
//! > which hits it is answered with, and the summaries it asked for are still computed over
//! > every selected document.
//!
//! It is a FETCH-phase section, so it is computed for the hits the page carries and for
//! nothing else: a document the query selected but the page does not carry runs no script.
//!
//! # The script is EXECUTED
//!
//! Nothing here reads the script's text: each declared script is compiled ONCE, by the bounded
//! engine embedded in this process ([`crate::state::scripting`]), and that compiled program is
//! run once per hit over the values that hit holds. So a name's value is what the caller's own
//! source computed, and a source this cluster cannot compile fails the search — the engine
//! compiles a shard's scripts before it executes the query, so such a request is answered with
//! the shard failure that compile raised rather than with hits that quietly carry no value.
//!
//! What a script sees is what this module puts in scope, through the preamble it compiles with
//! ([`PRELUDE`]):
//!
//! * `doc` — the per-document values the hit's index holds, one entry per field, each carrying
//!   its `values` list, the `value` the first of them is, and its `size()` and `empty`. A field
//!   the index holds values for but this hit holds none of carries an empty entry, so asking
//!   whether it is empty is answered and reading its value raises; a field the index holds no
//!   per-document values for at all (an analyzed `text` field with `fielddata` left off) has no
//!   entry, so a script reaching for one raises exactly as the engine's does;
//! * `params` — the parameters the script declared, with the hit's own `_source` beside them
//!   under `_source`.
//!
//! # What bounds it
//!
//! The engine's ceilings ([`crate::state::scripting`]) are the whole REQUEST's — one engine,
//! one memory ceiling, one step budget and one compile count for every script fields a search
//! declares, with a clock per phase — so a search declaring several of them over a large page
//! cannot add them up. Beside them, each index's own `index.max_script_fields` bounds how many
//! script fields one search of it may declare ([`MAX_SCRIPT_FIELDS`]), and the fields put in
//! `doc` are bounded by [`MAX_DOC_FIELDS`].
//!
//! WHERE IT RUNS: off the async worker serving the request
//! ([`super::monitor_run::off_the_async_worker`]), so no script occupies the worker the
//! runtime owes its health checks and its shutdown. Unlike a monitor run's conditions, these
//! run while this service's store is still held — they are computed over the page the scan
//! produced, which the scan holds that store for — so what bounds the hold is the budget
//! above, exactly as the scan's own analysis budget bounds the scan.

use std::collections::BTreeSet;

use ::serde_json::{json, Map, Value};
use aws_smithy_runtime_api::http::Response as RtResponse;

use crate::state::analysis::IndexAnalysis;
use crate::state::cluster_health::setting_number;
use crate::state::ingest;
use crate::state::scripting::{Budget, Program, Ran};
use crate::state::Domain;

use super::search::{token_of, value_order};
use super::{all_shards_failed, error, resolved_indexes, Selection, PARSING_EXCEPTION};

/// The member a search body declares its script fields under.
const SCRIPT_FIELDS: &str = "script_fields";

/// The member one script field names its script under.
const SCRIPT: &str = "script";

/// The members a script names its source, its language and its parameters under.
const SOURCE: &str = "source";
const LANG: &str = "lang";
const PARAMS: &str = "params";

/// The member a script field may name beside its script: whether a hit whose script raised is
/// answered without that field rather than failing the search.
const IGNORE_FAILURE: &str = "ignore_failure";

/// The member a hit carries the values its script fields produced in.
pub(super) const FIELDS_MEMBER: &str = "fields";

/// The name a script reads the hit's per-document values through, and the name it reads its
/// own parameters through.
const DOC: &str = "doc";

/// The member the hit's own source is put in `params` under.
const SOURCE_PARAM: &str = "_source";

/// The language this cluster's script engine registers, which is also the one a script that
/// names no language is read as: "Painless is the default language for scripts".
const PAINLESS_LANG: &str = crate::state::alerting::PAINLESS_LANG;

/// The setting each index bounds how many script fields one search of it may declare by, and
/// that setting's own default.
const MAX_SCRIPT_FIELDS_SETTING: &str = "max_script_fields";
const MAX_SCRIPT_FIELDS: i64 = 32;

/// How many fields of one hit are put in `doc`: the emulator's own bound on what one hit's
/// bindings cost, so a document carrying more members than any mapping names cannot multiply
/// the work one script run does.
const MAX_DOC_FIELDS: usize = 1_024;

/// The engine's error type for a script that could not be compiled or raised while running,
/// and the two reasons it carries for the two.
const SCRIPT_EXCEPTION: &str = "script_exception";
const COMPILE_ERROR: &str = "compile error";
const RUNTIME_ERROR: &str = "runtime error";

/// What a stop of this request's script budget calls the scripts it stopped.
const SUBJECT: &str = "the script fields of this search";

/// The script fields a search declared, compiled and ready to run — empty for a search that
/// declared none.
#[derive(Debug)]
pub(super) struct ScriptFields {
    fields: Vec<ScriptField>,
    /// This REQUEST's engine and what its scripts may spend in it: the fields above were
    /// compiled into it and are run in it, so every ceiling is the request's own.
    budget: Budget,
}

/// One declared script field: the name a hit carries its values under, the parameters its
/// script declared, and the compiled program that computes them.
#[derive(Debug)]
struct ScriptField {
    name: String,
    params: Value,
    /// Whether a hit whose script raised is answered without this field rather than failing
    /// the search — `ignore_failure`, as the request declared it.
    ignore_failure: bool,
    program: Program,
}

impl ScriptFields {
    /// The script fields `body` declares, each COMPILED — or the refusal the engine answers a
    /// section it cannot read, a limit it is past, or a script it cannot compile with.
    ///
    /// Read and compiled before anything is scanned, because that is where the engine does it:
    /// a shard parses a search source and compiles its scripts before executing the query, so
    /// a request carrying a script this cluster cannot compile is refused rather than answered
    /// with the section dropped.
    pub(super) fn of(
        body: &Value,
        domain: &Domain,
        named: &str,
    ) -> Result<Self, Box<RtResponse>> {
        let Some(section) = body.get(SCRIPT_FIELDS) else {
            return Ok(Self {
                fields: Vec::new(),
                budget: Budget::for_one_request(SUBJECT),
            });
        };
        // The engine reads the search source member by member and knows `script_fields` as an
        // object, so a value of another kind is the unknown key its reader reports — the same
        // wording every other member of the source answers that mistake with.
        let Some(declared) = section.as_object() else {
            return Err(Box::new(error(
                400,
                PARSING_EXCEPTION,
                &format!(
                    "Unknown key for a {} in [{SCRIPT_FIELDS}].",
                    token_of(section)
                ),
            )));
        };
        let limit = declared_limit(domain, named);
        if i64::try_from(declared.len()).unwrap_or(i64::MAX) > limit {
            return Err(Box::new(all_shards_failed(
                &shard_of(domain, named),
                ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                &format!(
                    "Trying to retrieve too many script_fields. Must be less than or equal to: \
                     [{limit}] but was [{}]. This limit can be set by changing the \
                     [index.{MAX_SCRIPT_FIELDS_SETTING}] index level setting.",
                    declared.len()
                ),
            )));
        }
        // ONE budget — and so ONE engine — for every script this request compiles and runs, so
        // a request declaring several cannot add the engine's ceilings up. Compiling RUNS the
        // caller's own source, so it happens off the async worker serving the request, as every
        // other step that performs caller source does
        // ([`super::monitor_run::off_the_async_worker`]).
        let budget = Budget::for_one_request(SUBJECT);
        let shard = shard_of(domain, named);
        super::monitor_run::off_the_async_worker(|| {
            let mut fields: Vec<ScriptField> = Vec::new();
            for (name, declared) in declared {
                fields.push(ScriptField::of(name, declared, &budget, &shard)?);
            }
            Ok(Self { fields, budget })
        })
    }

    /// Whether the search declared no script field at all.
    pub(super) fn is_empty(&self) -> bool {
        self.fields.is_empty()
    }

    /// The `fields` object each hit of `hits` is answered with — in the same order, one entry
    /// per hit, and `None` for a hit no script field produced a value for.
    ///
    /// Each hit's values are computed from the per-document values of ITS OWN index, so a
    /// search over several indexes reads each hit through the mappings of the index it came
    /// from. The scripts of one hit are run under the same budget as the scripts of every
    /// other, so the whole page's evaluation is bounded once.
    pub(super) fn answered(
        &self,
        domain: &Domain,
        hits: &[Selection],
    ) -> Result<Vec<Option<Value>>, Box<RtResponse>> {
        if self.is_empty() {
            return Ok(vec![None; hits.len()]);
        }
        // The PASS over the page is this request's next phase of script work: the scan that
        // produced the page happened between the compiles and here, and the clock that bounds
        // one phase is not charged what the scan took.
        self.budget.next_phase();
        // Running the caller's own source, so off the async worker for the reason the compile
        // is ([`Self::of`]).
        super::monitor_run::off_the_async_worker(|| self.evaluated(domain, hits))
    }

    /// The pass itself; see [`Self::answered`].
    fn evaluated(
        &self,
        domain: &Domain,
        hits: &[Selection],
    ) -> Result<Vec<Option<Value>>, Box<RtResponse>> {
        let mut answered: Vec<Option<Value>> = Vec::with_capacity(hits.len());
        // The mappings of the index the hits are coming from, resolved once per index rather
        // than once per hit: the scan answers a page in index order, so one reading of an
        // index serves every hit of it. No index is named by the empty name, so the first hit
        // always takes its own reading.
        let mut reading: (String, IndexAnalysis) = (String::new(), IndexAnalysis::default());
        for selection in hits {
            let (index_name, _, source) = &selection.hit;
            if &reading.0 != index_name {
                reading = (index_name.clone(), mappings_of(domain, index_name));
            }
            let held = doc_values(&reading.1, source);
            let mut computed = Map::new();
            for field in &self.fields {
                let bindings = json!({
                    DOC: held,
                    PARAMS: field.bound_params(source),
                });
                match field.program.ran(&self.budget, &bindings) {
                    // "The value of the script field is an array", so a script that produced
                    // one value produces a list of that one value and a script that produced a
                    // list produces it.
                    Ran::Produced(value) => {
                        computed.insert(field.name.clone(), listed(value));
                    }
                    // A field declared `ignore_failure` is simply absent from the hit whose
                    // script raised; every other raise is the shard failure the engine reports
                    // for a script it ran and could not finish.
                    Ran::Raised(_) if field.ignore_failure => {}
                    Ran::Raised(_) => {
                        return Err(Box::new(all_shards_failed(
                            index_name,
                            SCRIPT_EXCEPTION,
                            RUNTIME_ERROR,
                        )))
                    }
                    Ran::Stopped(reason) => {
                        return Err(Box::new(error(
                            400,
                            ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                            &reason,
                        )))
                    }
                }
            }
            answered.push((!computed.is_empty()).then(|| Value::Object(computed)));
        }
        Ok(answered)
    }
}

impl ScriptField {
    /// The one script field `declared` declares under `name`, compiled.
    fn of(
        name: &str,
        declared: &Value,
        budget: &Budget,
        shard: &str,
    ) -> Result<Self, Box<RtResponse>> {
        // The engine's reader expects an object here and says so, naming the token it was on.
        let Some(members) = declared.as_object() else {
            return Err(Box::new(error(
                400,
                PARSING_EXCEPTION,
                &format!(
                    "Expected [START_OBJECT] in [{name}] but found [{}]",
                    token_of(declared)
                ),
            )));
        };
        let mut script: Option<&Value> = None;
        let mut ignore_failure = false;
        for (member, value) in members {
            match member.as_str() {
                SCRIPT => script = Some(value),
                IGNORE_FAILURE => ignore_failure = value.as_bool().unwrap_or(false),
                _ => {
                    return Err(Box::new(error(
                        400,
                        PARSING_EXCEPTION,
                        &format!("Unknown key for a {} in [{member}].", token_of(value)),
                    )))
                }
            }
        }
        // A script is written either as its source alone or as an object naming that source,
        // and a field declaring no readable source declares no script at all.
        let (source, lang, params) = match script {
            Some(Value::String(source)) => (source.as_str(), PAINLESS_LANG, Value::Null),
            Some(Value::Object(script)) => (
                script
                    .get(SOURCE)
                    .and_then(Value::as_str)
                    .ok_or_else(|| Box::new(no_source()))?,
                script.get(LANG).and_then(Value::as_str).unwrap_or(PAINLESS_LANG),
                script.get(PARAMS).cloned().unwrap_or(Value::Null),
            ),
            _ => return Err(Box::new(no_source())),
        };
        // The engine compiles a script with the engine its language names, and it registers
        // one: a script naming another language is one no engine of this cluster can compile.
        if lang != PAINLESS_LANG {
            return Err(Box::new(all_shards_failed(
                shard,
                ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                &format!("script_lang not supported [{lang}]"),
            )));
        }
        let program = match Program::compiled(budget, PRELUDE, source) {
            Ok(program) => program,
            // The compile is the shard's, so the source the caller wrote raising inside it is
            // the shard failure a search carrying such a script answers with.
            Err(Ran::Raised(_)) => {
                return Err(Box::new(all_shards_failed(
                    shard,
                    SCRIPT_EXCEPTION,
                    COMPILE_ERROR,
                )))
            }
            Err(Ran::Stopped(reason)) => {
                return Err(Box::new(error(
                    400,
                    ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                    &reason,
                )))
            }
            // Unreachable: a compile answers no value.
            Err(_) => return Err(Box::new(no_source())),
        };
        Ok(Self {
            name: name.to_string(),
            params,
            ignore_failure,
            program,
        })
    }

    /// The `params` this field's script reads: the ones it declared, with the hit's own source
    /// beside them under `_source` — which is how a script reads a value the document holds
    /// but the index holds no per-document values for.
    fn bound_params(&self, source: &Value) -> Value {
        let mut params = match &self.params {
            Value::Object(declared) => declared.clone(),
            _ => Map::new(),
        };
        params.insert(SOURCE_PARAM.to_string(), source.clone());
        Value::Object(params)
    }
}

/// The refusal the engine answers a script field declaring no readable source with.
fn no_source() -> RtResponse {
    error(
        400,
        PARSING_EXCEPTION,
        &format!("must specify [{SOURCE}] for script"),
    )
}

/// One value as the script field carries it: "the value of the script field is an array", so a
/// script that produced a list produces that list and one that produced a single value — a
/// number, a text, `null` — produces the one-element list holding it.
fn listed(produced: Value) -> Value {
    match produced {
        Value::Array(values) => Value::Array(values),
        one => Value::Array(vec![one]),
    }
}

/// How many script fields one search over the indexes `named` names may declare: each INDEX's
/// own `index.max_script_fields`, so a request over several of them is bounded by the SMALLEST
/// among them — the first shard to refuse is the one whose index holds that limit. An index
/// stating none has the setting's own default ([`MAX_SCRIPT_FIELDS`]), which is also what
/// bounds a request resolving to no index of this domain at all.
fn declared_limit(domain: &Domain, named: &str) -> i64 {
    let mut limit = MAX_SCRIPT_FIELDS;
    for index in resolved_indexes(domain, Some(named))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|name| domain.indexes.get(name))
    {
        let stated = setting_number(&index.schema, MAX_SCRIPT_FIELDS_SETTING)
            .filter(|stated| *stated >= 0)
            .unwrap_or(MAX_SCRIPT_FIELDS);
        limit = limit.min(stated);
    }
    limit
}

/// The index whose shard a refusal taken before the scan comes from: the first index the path
/// resolves to, or the path itself where it resolves to none of this domain's indexes.
fn shard_of(domain: &Domain, named: &str) -> String {
    resolved_indexes(domain, Some(named))
        .unwrap_or_default()
        .first()
        .map_or_else(|| named.to_string(), ToString::to_string)
}

/// The mappings a hit's values are read through: its own index's, or none at all for a hit of
/// a remote cluster, whose mappings this domain does not hold — the same reading the scan
/// gives such a document.
fn mappings_of(domain: &Domain, index_name: &str) -> IndexAnalysis {
    match domain.indexes.get(index_name) {
        Some(index) => IndexAnalysis::of(&index.schema),
        None => IndexAnalysis::default(),
    }
}

/// The per-document values one hit's index holds, as the `doc` a script reads them through:
/// one entry per field the hit's index holds values for, each entry the SORTED list of the
/// values that hit holds.
///
/// Sorted because that is what per-document values are — the engine holds them in order, which
/// is what makes `doc['<field>'].value` the first of them — and ordered by the same reading
/// every other reader of a field's values compares them with
/// ([`super::search::value_order`]).
///
/// A field the index holds values for but the HIT holds none of carries an EMPTY entry, so a
/// script asking whether it is empty is answered and one reading its value raises, which is
/// what a field with no value for this document means. A field the index holds no per-document
/// values for at all — an analyzed field with `fielddata` left off — carries no entry, so a
/// script reaching for one raises rather than reading a value the index could not have given
/// it. A value that is not a scalar, and `null`, are values no field holds.
fn doc_values(analysis: &IndexAnalysis, source: &Value) -> Value {
    let mut held: Map<String, Value> = Map::new();
    for field in named_fields(analysis, source) {
        if analysis.needs_fielddata(&field) {
            continue;
        }
        let mut values: Vec<Value> = analysis
            .held(source, &field)
            .into_iter()
            .filter(|value| !value.is_null() && !value.is_object() && !value.is_array())
            .collect();
        values.sort_by(value_order);
        held.insert(field, Value::Array(values));
    }
    Value::Object(held)
}

/// Every field one hit may hold per-document values for: the ones the index MAPS — its
/// declared fields and their multi-fields — and the ones the DOCUMENT itself holds, which is
/// where a dynamically mapped field appears. Bounded by [`MAX_DOC_FIELDS`].
fn named_fields(analysis: &IndexAnalysis, source: &Value) -> BTreeSet<String> {
    let mut named: BTreeSet<String> = analysis.mapped_fields().into_iter().collect();
    let mut pending: Vec<(String, &Value)> = vec![(String::new(), source)];
    while let Some((path, node)) = pending.pop() {
        if named.len() >= MAX_DOC_FIELDS {
            break;
        }
        match node {
            Value::Object(members) => {
                for (member, value) in members {
                    let nested = if path.is_empty() {
                        member.clone()
                    } else {
                        format!("{path}.{member}")
                    };
                    pending.push((nested, value));
                }
            }
            _ if !path.is_empty() => {
                named.insert(path);
            }
            _ => {}
        }
    }
    named.into_iter().take(MAX_DOC_FIELDS).collect()
}

/// The host's own JS every script field is compiled with in front of it: what `doc` and
/// `params` ARE inside a script.
///
/// `doc` is built here rather than handed over as it stands, because a field's per-document
/// values are reached through an object rather than as the list itself: `.value` is the first
/// of them — and a field holding none raises, as the engine's does, rather than reading as
/// nothing — while `.values`, `.size()`, `.empty` and `.length` report the list.
const PRELUDE: &str = "const doc = (function (held) { const reached = Object.create(null); \
     for (const name of Object.keys(held)) { const values = held[name]; reached[name] = { \
     values: values, \
     get value() { if (values.length === 0) { \
     throw new Error(\"A document doesn't have a value for a field!\"); } return values[0]; }, \
     get empty() { return values.length === 0; }, \
     get length() { return values.length; }, \
     size: function () { return values.length; }, \
     getValue: function (missing) { return values.length === 0 ? missing : values[0]; } \
     }; } return reached; })(__bindings.doc); \
     const params = __bindings.params;";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::scripting::BINDINGS;

    /// RULE: the bindings name the prelude reads out of is the engine's own, so the two cannot
    /// drift apart.
    #[test]
    fn the_prelude_reads_the_bindings_the_engine_hands_over() {
        assert!(
            PRELUDE.contains(&format!("{BINDINGS}.{DOC}"))
                && PRELUDE.contains(&format!("{BINDINGS}.{PARAMS}")),
            "case \"the prelude's bindings\": expected it to read {BINDINGS} for both names, \
             got {PRELUDE:?}"
        );
    }

    /// RULE: a script's value is answered as an ARRAY — the list it produced, or the
    /// one-element list holding the single value it produced.
    #[test]
    fn a_produced_value_is_answered_as_an_array() {
        let rows: [(&str, Value, Value); 5] = [
            ("a number", json!(14), json!([14])),
            ("a text", json!("east"), json!(["east"])),
            ("a boolean", json!(true), json!([true])),
            ("no value at all", Value::Null, json!([null])),
            ("a list", json!([1, 2]), json!([1, 2])),
        ];
        for (case, produced, expected) in rows {
            let answered = listed(produced);
            assert_eq!(
                answered, expected,
                "case {case:?}: expected {expected:?}, got {answered:?}"
            );
        }
    }
}
