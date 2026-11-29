// SPDX-License-Identifier: CC0-1.0

//! WHETHER a `JSON` `SchemaDefinition` that IS JSON describes a JSON SCHEMA — the second
//! question the schema registry asks of such a definition, after whether the text is JSON at
//! all ([`super::schema_definition_json`]).
//!
//! A `JSON` schema document is itself a JSON document, so being JSON says nothing about
//! being a schema: the vocabulary pins what each keyword may carry (`type` names one of the
//! seven instance types or a list of them, `properties` maps a name to a schema, `required`
//! lists distinct names, a length or count keyword carries a non-negative integer), and a
//! document that breaks one of those describes no schema. That question is the META-SCHEMA
//! of the dialect the document is written in applied to the document as an INSTANCE, which
//! is what is done here: the registry's verdict on such a definition is a validator's
//! finding list rather than a parse position.
//!
//! The findings are reported as the validator states them, in the shape the registry answers
//! with: the whole list bracketed and comma-separated, each entry the JSON PATH of the
//! offending keyword in the SUBMITTED document, then what the meta-schema wanted there
//! (recorded: a draft-07 document whose `type` keyword carries a bare word that names no
//! instance type is reported with that keyword's enumeration finding and the finding of the
//! `anyOf` the keyword is declared through). Nothing of the document itself is echoed: the
//! path says where to look, which is the only reading a caller holding a 170000-character
//! definition has.
//!
//! The dialect is the document's own `$schema`, defaulting to the newest the registry
//! documents for this format. A document declaring a dialect outside that set is NOT judged
//! here — a definition this emulator cannot state a finding about is never reported as no
//! schema — and neither is one the meta-schema of its dialect accepts.

use ::serde_json::Value;

/// The keyword a JSON Schema document declares its dialect with.
const SCHEMA_DIALECT: &str = "$schema";

/// The meta-schema URLs of the JSON Schema dialects the schema registry documents for its
/// `JSON` data format (draft-04, draft-06 and draft-07), newest first: a definition is
/// judged against the one its `$schema` names, and against the first of them when it names
/// none.
///
/// Source: the AWS Glue schema registry's own account of the `JSON` data format, which names
/// those three drafts. The URLs are each draft's canonical identifier with the empty fragment
/// a document may spell it with left off, which is how a dialect is matched
/// ([`dialect_url`]).
const DIALECT_URLS: [&str; 3] = [
    "http://json-schema.org/draft-07/schema",
    "http://json-schema.org/draft-06/schema",
    "http://json-schema.org/draft-04/schema",
];

/// How the registry's validator states the finding of an `anyOf` keyword no branch of which
/// the document satisfies — the keyword the vocabulary declares `type` through, so this is
/// the finding reported beside a `type` value that names no instance type.
///
/// Recorded for this operation, as fixed text: the branches that apply are reported first,
/// each with its own finding, and this states that none of them held.
const ANY_OF_FINDING: &str = "should be valid to any of the schemas array";

/// How many findings ONE report quotes.
///
/// A report is carried by a member the model admits 5000 characters of
/// (`SchemaValidationError`) and each finding costs more than five of them, so a list this
/// long already states more than any report can carry. Every finding is about one keyword of
/// the submitted definition, which the modelled `SchemaDefinitionString` bounds at 170000
/// characters, so what the findings of ONE definition cost is bounded by the request the
/// model already bounds; this is the bound on the text they are built into.
const MAX_REPORTED_FINDINGS: usize = 1000;

/// How deep into the validator's report the findings are read.
///
/// The report follows the nesting of the submitted definition, and the JSON reader admits at
/// most 128 levels of nesting in one ([`super::unreadable_definition_json`] refuses a deeper
/// definition), each level of which the meta-schema adds a fixed few levels of report to — so
/// this is far past the deepest report a definition that was read at all can produce. A Rust
/// stack that runs out aborts the process rather than failing the one request, so the walk
/// stops rather than descending on whatever the evaluator hands it.
const MAX_REPORT_DEPTH: usize = 1024;

/// Why `definition` describes no JSON Schema document, as the registry's validator states
/// it: the bracketed finding list, or `None` when the meta-schema of the document's dialect
/// accepts it — and `None`, too, for text that is not JSON (which
/// [`super::unreadable_definition_json`] reads) and for a dialect outside [`DIALECT_URLS`].
#[must_use]
pub fn definition_is_no_json_schema(definition: &str) -> Option<String> {
    let document: Value = ::serde_json::from_str(definition).ok()?;
    let dialect = dialect_url(&document)?;
    let meta = meta_schema(dialect)?;
    let failed = meta.schemas.validate(&document, meta.index).err()?;
    let mut findings = Vec::new();
    collect(&failed, &document, &mut findings, MAX_REPORT_DEPTH);
    let reported: Vec<String> = findings
        .iter()
        .take(MAX_REPORTED_FINDINGS)
        .map(|finding| format!("{}: {}", json_path(&finding.pointer, &document), finding.wanted))
        .collect();
    (!reported.is_empty()).then(|| format!("[{}]", reported.join(", ")))
}

/// The meta-schema URL `document` is judged against: the dialect its `$schema` names, the
/// newest dialect the registry documents when it declares none, and `None` when it names one
/// outside that set — a document written in a dialect whose vocabulary this emulator holds no
/// meta-schema for supports no finding.
///
/// A document that declares no dialect AS A NAME — one carrying something else under the
/// keyword, and one that is no object at all — is judged against the newest dialect, which is
/// what reports what that keyword, or the document itself, was required to be.
fn dialect_url(document: &Value) -> Option<&'static str> {
    let Some(declared) = document.get(SCHEMA_DIALECT).and_then(Value::as_str) else {
        return Some(DIALECT_URLS[0]);
    };
    // A dialect may be spelled with the empty fragment (`…/schema#`) or without it, and under
    // either scheme, so those spellings name the same vocabulary.
    let declared = declared.trim_end_matches('#');
    let named = declared
        .strip_prefix("https://")
        .or_else(|| declared.strip_prefix("http://"))
        .unwrap_or(declared);
    DIALECT_URLS
        .into_iter()
        .find(|url| url.trim_start_matches("http://") == named)
}

/// One dialect's meta-schema, compiled once: the evaluator and the handle of the compiled
/// document in it.
struct MetaSchema {
    /// The evaluator holding the compiled meta-schema.
    schemas: ::boon::Schemas,
    /// The handle of the meta-schema in [`MetaSchema::schemas`].
    index: ::boon::SchemaIndex,
}

/// The compiled meta-schema of `dialect`, or `None` when this evaluator holds no document for
/// it.
///
/// Compiled ONCE for the life of the process: a meta-schema is a fixed document, so every
/// definition judged against a dialect is judged by the same compilation.
fn meta_schema(dialect: &str) -> Option<&'static MetaSchema> {
    static COMPILED: ::std::sync::OnceLock<Vec<(&'static str, MetaSchema)>> =
        ::std::sync::OnceLock::new();
    COMPILED
        .get_or_init(|| {
            DIALECT_URLS
                .into_iter()
                .filter_map(|url| compiled_meta_schema(url).map(|meta| (url, meta)))
                .collect()
        })
        .iter()
        .find(|(url, _)| *url == dialect)
        .map(|(_, meta)| meta)
}

/// `dialect`'s meta-schema compiled, or `None` when the evaluator does not hold that
/// document: the dialects' own meta-schemas are the evaluator's, so nothing is loaded from
/// anywhere.
fn compiled_meta_schema(dialect: &str) -> Option<MetaSchema> {
    let mut compiler = ::boon::Compiler::new();
    // Replaces the loader the evaluator comes with, so a resource outside the meta-schemas
    // it already holds resolves to nothing instead of being fetched ([`NoSchemaResources`]).
    compiler.use_loader(Box::new(NoSchemaResources));
    let mut schemas = ::boon::Schemas::new();
    let index = compiler.compile(dialect, &mut schemas).ok()?;
    Some(MetaSchema { schemas, index })
}

/// The schema resources an evaluation resolves beyond the meta-schemas the evaluator already
/// holds: NONE.
///
/// A `SchemaDefinition` is a document any caller submits and it is judged as an INSTANCE
/// here, so nothing in it is ever resolved — but a reference is a dynamic mechanism, and
/// registering this as the compiler's loader is what says that no URL a document could name
/// reaches the host's filesystem or network.
#[derive(Debug)]
struct NoSchemaResources;

impl ::boon::UrlLoader for NoSchemaResources {
    fn load(&self, _url: &str) -> Result<Value, Box<dyn ::std::error::Error>> {
        Err("this emulator resolves no schema resource outside the JSON Schema meta-schemas \
             it holds"
            .into())
    }
}

/// One finding about one node of the submitted document.
#[derive(Debug)]
struct Finding {
    /// WHERE in the document the keyword that failed sits, as the JSON pointer the evaluator
    /// reports — turned into the path a finding names it by ([`json_path`]).
    pointer: String,
    /// What the meta-schema wanted there, as the validator words it.
    wanted: String,
    /// Whether the finding is that the node is not of the type the schema declares — the one
    /// finding a branch of a combinator is passed over for ([`collect`]).
    type_mismatch: bool,
}

/// What one error node of the evaluator's report contributes to the finding list.
enum Reading {
    /// Nothing of its own: a node that only leads to the keywords that failed under it (the
    /// document as a whole, a reference followed, a conjunction of subschemas).
    Structural,
    /// Its own finding, stated AFTER the findings of the branches under it: a combinator
    /// reports what each branch said before saying that no branch held.
    Combinator(&'static str),
    /// A keyword's own finding.
    Leaf {
        /// What the keyword wanted, as the validator words it.
        wanted: String,
        /// See [`Finding::type_mismatch`].
        type_mismatch: bool,
    },
}

/// The findings of the error node `error` and everything under it, appended to `findings` in
/// the order a report states them: the keywords that failed, each before the combinator that
/// asked for them.
///
/// A branch of a combinator the document's node could never satisfy BECAUSE OF ITS TYPE is
/// passed over rather than reported: a vocabulary states an alternative as "this type, or a
/// list of them", and the branch whose type the node does not have is not the one a caller
/// has to fix — the branches that DO apply are what names the fault.
///
/// `depth` is how many levels of the report are left to read ([`MAX_REPORT_DEPTH`]).
fn collect(
    error: &::boon::ValidationError,
    document: &Value,
    findings: &mut Vec<Finding>,
    depth: usize,
) {
    let Some(depth) = depth.checked_sub(1) else {
        return;
    };
    let pointer = error.instance_location.to_string();
    // The node the keyword was applied to, where the report's pointer resolves to one: a
    // finding about the node's TYPE names the type the document's own node has.
    let node = document.pointer(&pointer);
    match reading(&error.kind, node) {
        Reading::Structural => {
            for cause in &error.causes {
                collect(cause, document, findings, depth);
            }
        }
        Reading::Combinator(wanted) => {
            for cause in &error.causes {
                let mut branch = Vec::new();
                collect(cause, document, &mut branch, depth);
                let inapplicable = matches!(branch.as_slice(), [only]
                    if only.type_mismatch && only.pointer == pointer);
                if !inapplicable {
                    findings.append(&mut branch);
                }
            }
            findings.push(Finding {
                pointer,
                wanted: wanted.to_string(),
                type_mismatch: false,
            });
        }
        Reading::Leaf {
            wanted,
            type_mismatch,
        } => findings.push(Finding {
            pointer,
            wanted,
            type_mismatch,
        }),
    }
}

/// What one error class of the evaluator's report says, as the registry's validator words it.
///
/// The enumeration finding and the `anyOf` one are the wordings recorded for this operation;
/// the others are that same validator's wordings for the keywords a meta-schema constrains a
/// schema document with — a bound, a count, a distinctness, a declared type, a property
/// required or not admitted. A class outside this set is reported with the evaluator's own
/// text: a wording invented per keyword here would be one no validator produced.
fn reading(kind: &::boon::ErrorKind, node: Option<&Value>) -> Reading {
    let leaf = |wanted: String| Reading::Leaf {
        wanted,
        type_mismatch: false,
    };
    match kind {
        // The document as a whole, a reference followed, and a conjunction: each only leads
        // to the keyword that actually failed, which is what a finding names.
        ::boon::ErrorKind::Group
        | ::boon::ErrorKind::Schema { .. }
        | ::boon::ErrorKind::Reference { .. }
        | ::boon::ErrorKind::AllOf => Reading::Structural,
        ::boon::ErrorKind::AnyOf => Reading::Combinator(ANY_OF_FINDING),
        // The node's own JSON type beside the ones the schema declares — the finding a
        // branch of a combinator is passed over for.
        ::boon::ErrorKind::Type { got, want } => Reading::Leaf {
            wanted: format!(
                "{} found, {} expected",
                node.map_or_else(|| got.to_string(), json_type),
                types(want)
            ),
            type_mismatch: true,
        },
        // The values the keyword enumerates, each as it reads rather than as JSON quotes it.
        ::boon::ErrorKind::Enum { want } => leaf(format!(
            "does not have a value in the enumeration [{}]",
            want.iter()
                .map(plain_value)
                .collect::<Vec<String>>()
                .join(", ")
        )),
        ::boon::ErrorKind::Required { want } => match want.first() {
            Some(property) => leaf(format!("required property '{property}' not found")),
            None => leaf(kind.to_string()),
        },
        ::boon::ErrorKind::Minimum { want, .. } => {
            leaf(format!("must have a minimum value of {want}"))
        }
        ::boon::ErrorKind::Maximum { want, .. } => {
            leaf(format!("must have a maximum value of {want}"))
        }
        ::boon::ErrorKind::ExclusiveMinimum { want, .. } => {
            leaf(format!("must have an exclusive minimum value of {want}"))
        }
        ::boon::ErrorKind::ExclusiveMaximum { want, .. } => {
            leaf(format!("must have an exclusive maximum value of {want}"))
        }
        ::boon::ErrorKind::MultipleOf { want, .. } => {
            leaf(format!("must be multiple of {want}"))
        }
        ::boon::ErrorKind::UniqueItems { .. } => {
            leaf("the items in the array must be unique".to_string())
        }
        ::boon::ErrorKind::MinItems { want, .. } => leaf(format!(
            "there must be a minimum of {want} items in the array"
        )),
        ::boon::ErrorKind::MaxItems { want, .. } => leaf(format!(
            "there must be a maximum of {want} items in the array"
        )),
        other => leaf(other.to_string()),
    }
}

/// The instance types a `type` keyword declares, as a finding names them: the name alone
/// where it declares one, and the bracketed list where it declares several — listed as the
/// evaluator holds them, which is the vocabulary's own order of the instance types rather
/// than the order the keyword happens to spell them in.
fn types(want: &::boon::Types) -> String {
    let declared: Vec<String> = want.iter().map(|kind| kind.to_string()).collect();
    match declared.as_slice() {
        [only] => only.clone(),
        _ => format!("[{}]", declared.join(", ")),
    }
}

/// The JSON type of a node of the submitted document, as JSON Schema names the types a
/// `type` keyword declares: a number written without a fractional part is an `integer`,
/// which is the type the vocabulary counts it as.
fn json_type(node: &Value) -> String {
    match node {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) if number.is_i64() || number.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
    .to_string()
}

/// One enumerated value as a finding states it: a name as it reads, and anything else as
/// JSON writes it — the enumerations a meta-schema states are of keyword names, which a
/// finding names unquoted.
fn plain_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// WHERE in the submitted document a finding sits, as the path a report names it by: `$` for
/// the document itself, a step into a member by name, and a step into an element by
/// position.
///
/// `pointer` is the JSON pointer the evaluator reports the node at, so a member name
/// carrying a character a pointer escapes is read back before being named
/// ([`::service_common::json_pointer::decoded_segment`]). Whether a step is into an element
/// or into a member is read off `document` rather than off the token, so a member whose name
/// reads like a position is still named as a member.
fn json_path(pointer: &str, document: &Value) -> String {
    let mut path = String::from("$");
    let mut node = Some(document);
    for token in pointer.split('/').skip(1) {
        let step = ::service_common::json_pointer::decoded_segment(token);
        match node {
            Some(Value::Array(elements)) => {
                path.push_str(&format!("[{step}]"));
                node = step.parse::<usize>().ok().and_then(|at| elements.get(at));
            }
            _ => {
                if plain_member_name(&step) {
                    path.push('.');
                    path.push_str(&step);
                } else {
                    path.push_str(&format!("['{step}']"));
                }
                node = node.and_then(|value| value.get(&step));
            }
        }
    }
    path
}

/// Whether a member name is one a path names with a dot — a name of word characters that
/// does not open with a digit. Every other name is quoted inside brackets, so a name
/// carrying a dot, a bracket or a space still names ONE step.
fn plain_member_name(name: &str) -> bool {
    let mut characters = name.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The finding a `type` keyword carrying a value that names no instance type earns,
    /// which is the draft's own list of the seven instance types.
    fn enumeration() -> String {
        "does not have a value in the enumeration [array, boolean, integer, null, number, \
         object, string]"
            .to_string()
    }

    /// RULE: a definition that IS JSON is a schema document exactly when the meta-schema of
    /// the dialect it declares accepts it, and one it does not accept reads as that
    /// validator's findings — each naming the path of the offending keyword in the
    /// SUBMITTED document.
    ///
    /// The rows differ along what the reading generalises over: the keyword that breaks the
    /// vocabulary (a declared type, a map of schemas, a list of names, a distinctness, a
    /// bound), where in the document it sits (the document itself, a property, two levels
    /// down, an element of a list), how a path names the step to it, which dialect the
    /// document declares, and whether it declares one at all.
    #[test]
    fn a_definition_that_describes_no_schema_reads_as_the_validators_findings() {        let listed = enumeration();
        let cases: Vec<(&str, &str, Option<String>)> = vec![
            (
                "a draft-07 document whose property's type names no instance type",
                r#"{"$schema":"http://json-schema.org/draft-07/schema#","type":"object","properties":{"id":{"type":"notarealtype"}}}"#,
                Some(format!(
                    "[$.properties.id.type: {listed}, $.properties.id.type: {ANY_OF_FINDING}]"
                )),
            ),
            (
                "the same fault at the document's own type keyword",
                r#"{"type":"notarealtype"}"#,
                Some(format!("[$.type: {listed}, $.type: {ANY_OF_FINDING}]")),
            ),
            (
                "the same fault two levels down",
                r#"{"type":"object","properties":{"user":{"type":"object","properties":{"id":{"type":"notarealtype"}}}}}"#,
                Some(format!(
                    "[$.properties.user.properties.id.type: {listed}, \
                     $.properties.user.properties.id.type: {ANY_OF_FINDING}]"
                )),
            ),
            (
                "a property name a path quotes",
                r#"{"type":"object","properties":{"my field":{"type":"notarealtype"}}}"#,
                Some(format!(
                    "[$.properties['my field'].type: {listed}, \
                     $.properties['my field'].type: {ANY_OF_FINDING}]"
                )),
            ),
            (
                "a type keyword listing a word that names no instance type",
                r#"{"type":["object","notarealtype"]}"#,
                Some(format!(
                    "[$.type: {listed}, $.type[1]: {listed}, $.type: {ANY_OF_FINDING}]"
                )),
            ),
            (
                "properties carrying something that is no map of schemas",
                r#"{"properties":"id"}"#,
                Some("[$.properties: string found, object expected]".to_string()),
            ),
            (
                "a required list carrying something that is no name",
                r#"{"type":"object","required":["id",7]}"#,
                Some("[$.required[1]: integer found, string expected]".to_string()),
            ),
            (
                "a required list naming the same property twice",
                r#"{"type":"object","required":["id","id"]}"#,
                Some("[$.required: the items in the array must be unique]".to_string()),
            ),
            (
                "a negative length bound",
                r#"{"minLength":-1}"#,
                Some("[$.minLength: must have a minimum value of 0]".to_string()),
            ),
            (
                "the same fault in a draft-04 document",
                r#"{"$schema":"http://json-schema.org/draft-04/schema#","type":"notarealtype"}"#,
                Some(format!("[$.type: {listed}, $.type: {ANY_OF_FINDING}]")),
            ),
            (
                "the same fault in a draft-06 document",
                r#"{"$schema":"http://json-schema.org/draft-06/schema#","type":"notarealtype"}"#,
                Some(format!("[$.type: {listed}, $.type: {ANY_OF_FINDING}]")),
            ),
            (
                "a draft-07 document",
                r#"{"$schema":"http://json-schema.org/draft-07/schema#","type":"object","properties":{"id":{"type":"integer"}},"required":["id"],"additionalProperties":false}"#,
                None,
            ),
            ("a document declaring no dialect", r#"{"type":"object"}"#, None),
            ("the schema admitting everything", "true", None),
            (
                "a definition that is JSON but no schema document at all",
                r#""not a schema""#,
                Some("[$: string found, [boolean, object] expected]".to_string()),
            ),
            (
                "a dialect keyword carrying something that is no name",
                r#"{"$schema":7,"type":"object"}"#,
                Some("[$['$schema']: integer found, string expected]".to_string()),
            ),
        ];
        for (case, definition, expected) in cases {
            let read = definition_is_no_json_schema(definition);
            assert_eq!(
                read.as_deref(),
                expected.as_deref(),
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }
}
