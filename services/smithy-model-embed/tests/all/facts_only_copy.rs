// SPDX-License-Identifier: CC0-1.0

//! What a facts-only copy of a model IS: the same JSON document with the named entries
//! gone, whatever shape the document holds them in.
//!
//! Each case is one form a Smithy model holds a trait entry in — alone in its object, before
//! a sibling, after one, between two, nested inside another trait's value, with a value that
//! is a string, an object or an array, and with text that could be mistaken for structure.
//! The cases are written as the TEXT of a document, because where an entry sits among its
//! siblings is part of what each one checks; the copy is then judged by what it MEANS — it is
//! parsed, and compared against the same removal made on the parsed model.

use serde_json::Value;

/// The entries the cases drop: the prose and the generator's test material together, which
/// is the set a crate embedding a model for its wire facts has no reader for.
fn dropped() -> Vec<&'static str> {
    smithy_model_embed::PROSE
        .iter()
        .chain(smithy_model_embed::TEST_CASES.iter())
        .copied()
        .collect()
}

/// `value` with every entry whose key is one of `keys` removed, written here as the
/// INDEPENDENT answer each case is checked against.
fn removed(value: &Value, keys: &[&str]) -> Value {
    match value {
        Value::Object(members) => Value::Object(
            members
                .iter()
                .filter(|(name, _)| !keys.contains(&name.as_str()))
                .map(|(name, held)| (name.clone(), removed(held, keys)))
                .collect(),
        ),
        Value::Array(held) => Value::Array(held.iter().map(|one| removed(one, keys)).collect()),
        _ => value.clone(),
    }
}

/// Every form a model holds a dropped entry in, as (what the case is, that document's text).
const CASES: [(&str, &str); 16] = [
    (
        "the only entry of its object",
        r#"{"shapes":{"A":{"traits":{"smithy.api#documentation":"<p>A.</p>"}}}}"#,
    ),
    (
        "before a sibling",
        r#"{"traits":{"smithy.api#documentation":"<p>A.</p>","smithy.api#required":{}}}"#,
    ),
    (
        "after a sibling",
        r#"{"traits":{"smithy.api#required":{},"smithy.api#documentation":"<p>A.</p>"}}"#,
    ),
    (
        "between two siblings",
        r#"{"traits":{"smithy.api#httpLabel":{},"smithy.api#documentation":"<p>A.</p>","smithy.api#required":{}}}"#,
    ),
    (
        "twice over, in two shapes",
        r#"{"shapes":{"A":{"traits":{"smithy.api#documentation":"<p>A.</p>","smithy.api#error":"client"}},"B":{"traits":{"smithy.api#documentation":"<p>B.</p>"}}}}"#,
    ),
    (
        "an entry whose value is an array of objects",
        r#"{"traits":{"smithy.api#examples":[{"title":"One","input":{"Name":"a"}}],"smithy.api#http":{"method":"POST","uri":"/one"}}}"#,
    ),
    (
        "an entry whose value is an object of arrays",
        r#"{"traits":{"smithy.rules#endpointTests":{"testCases":[{"expect":{"endpoint":{"url":"https://a"}}}]},"smithy.api#paginated":{"inputToken":"NextToken"}}}"#,
    ),
    (
        "an entry whose value is deeply nested",
        r#"{"traits":{"smithy.test#smokeTests":[{"id":"a","params":{"A":[1,2,{"B":true}]}}],"smithy.api#jsonName":"a"}}"#,
    ),
    (
        "an entry held inside an array, not an object",
        r#"{"cases":[{"smithy.api#documentation":"<p>A.</p>","keep":1},{"keep":2}]}"#,
    ),
    (
        "prose carrying the punctuation of a document",
        r#"{"traits":{"smithy.api#documentation":"<p>{\"a\": [1,2]} and \"quoted\", \\ too</p>","smithy.api#required":{}}}"#,
    ),
    (
        "prose naming a dropped entry's own key",
        r#"{"traits":{"smithy.api#documentation":"the \"smithy.api#documentation\": trait","smithy.api#required":{}}}"#,
    ),
    (
        "a KEPT entry whose value names a dropped key",
        r#"{"traits":{"smithy.api#jsonName":"smithy.api#documentation"}}"#,
    ),
    (
        "kept entries whose values are a number, a boolean and null",
        r#"{"traits":{"smithy.api#documentation":"<p>A.</p>","smithy.api#range":{"min":1,"max":1000},"smithy.api#default":0,"smithy.api#sparse":true,"smithy.api#box":null}}"#,
    ),
    (
        "non-ASCII prose beside non-ASCII facts",
        r#"{"traits":{"smithy.api#documentation":"<p>Übergröße — 日本語</p>","smithy.api#enumValue":"日本語"}}"#,
    ),
    (
        "a document holding nothing to drop",
        r#"{"shapes":{"A":{"type":"structure","members":{"N":{"target":"smithy.api#String"}}}}}"#,
    ),
    ("an empty document", r#"{}"#),
];

#[test]
fn a_facts_only_copy_is_the_model_without_those_entries() {
    let keys = dropped();
    for (case, model) in CASES {
        let copy = smithy_model_embed::without(model, &keys)
            .unwrap_or_else(|error| panic!("case {case:?}: the model must be read: {error}"));
        let read: Value = serde_json::from_str(&copy)
            .unwrap_or_else(|error| panic!("case {case:?}: the copy must parse: {error}; {copy}"));
        let document: Value = serde_json::from_str(model).expect("the case is a document");
        let expected = removed(&document, &keys);
        assert_eq!(
            read, expected,
            "case {case:?}: expected the model without the dropped entries, got {read:?}"
        );
    }
}

#[test]
fn a_facts_only_copy_holds_no_dropped_key() {
    let keys = dropped();
    for (case, model) in CASES {
        let copy = smithy_model_embed::without(model, &keys).expect("the case is a document");
        for key in &keys {
            let quoted = format!("\"{key}\":");
            assert!(
                !copy.contains(&quoted),
                "case {case:?}: expected no {key} entry, got {copy}"
            );
        }
    }
}

#[test]
fn an_entry_not_named_is_kept() {
    // Dropping NOTHING must leave the whole document: the removal takes out the entries it
    // is given and nothing besides.
    for (case, model) in CASES {
        let copy = smithy_model_embed::without(model, &[]).expect("the case is a document");
        let read: Value = serde_json::from_str(&copy).expect("the copy is a document");
        let document: Value = serde_json::from_str(model).expect("the case is a document");
        assert_eq!(
            read, document,
            "case {case:?}: expected the model unchanged, got {read:?}"
        );
    }
}

#[test]
fn only_the_entries_named_are_dropped() {
    // One case at a time, each key on its own: an entry goes only when it is the one named.
    let model = r#"{"traits":{"smithy.api#documentation":"<p>A.</p>","smithy.api#examples":[],
                    "smithy.rules#endpointTests":{},"smithy.api#required":{}}}"#;
    for key in dropped() {
        let copy = smithy_model_embed::without(model, &[key]).expect("the model is a document");
        let read: Value = serde_json::from_str(&copy).expect("the copy is a document");
        let expected = removed(
            &serde_json::from_str::<Value>(model).expect("the model is a document"),
            &[key],
        );
        assert_eq!(
            read, expected,
            "case {key:?}: expected only that entry dropped, got {read:?}"
        );
    }
}

#[test]
fn a_model_that_is_not_a_document_is_refused() {
    // The copy is made by the reader's own parser, so text that is not a model is an error
    // for the build to fail on rather than something half read.
    for case in ["", "{", "{\"shapes\":}", "not a document"] {
        assert!(
            smithy_model_embed::without(case, &smithy_model_embed::PROSE).is_err(),
            "case {case:?}: expected no copy of text that is not a document"
        );
    }
}

#[test]
fn whitespace_between_entries_is_not_a_fact_of_the_model() {
    // A model that is not minified holds the same entries: the one checked here is pretty
    // printed, with the dropped entry first, last and alone in its object.
    let pretty = "{\n  \"traits\": {\n    \"smithy.api#documentation\": \"<p>A.</p>\",\n    \
                  \"smithy.api#required\": {}\n  },\n  \"other\": {\n    \
                  \"smithy.api#required\": {},\n    \"smithy.api#documentation\": \"<p>B.</p>\"\n  \
                  },\n  \"last\": {\n    \"smithy.api#documentation\": \"<p>C.</p>\"\n  }\n}";
    let copy = smithy_model_embed::without(pretty, &smithy_model_embed::PROSE)
        .expect("the model is a document");
    let read: Value =
        serde_json::from_str(&copy).unwrap_or_else(|error| panic!("the copy must parse: {error}"));
    let expected: Value = serde_json::from_str(
        "{\"traits\":{\"smithy.api#required\":{}},\"other\":{\"smithy.api#required\":{}},\"last\":{}}",
    )
    .expect("the expectation parses");
    assert_eq!(
        read, expected,
        "expected the pretty printed model without its prose, got {read:?}"
    );
}
