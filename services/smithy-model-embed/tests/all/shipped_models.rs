// SPDX-License-Identifier: CC0-1.0

//! The rule over every Smithy model this workspace ships, not only over written cases: the
//! facts-only copy of a model MEANS the model with the dropped entries gone, and carries
//! nothing else away with them.
//!
//! The models are the real files the service crates are generated from — hundreds of them,
//! every protocol, from a few kilobytes to several megabytes — so each one is a case of its
//! own: every form a published AWS model holds a trait entry in is covered by the corpus
//! rather than by a list written here.

use serde_json::Value;

/// The entries a crate embedding a model for its wire facts has no reader for.
fn dropped() -> Vec<&'static str> {
    smithy_model_embed::PROSE
        .iter()
        .chain(smithy_model_embed::TEST_CASES.iter())
        .copied()
        .collect()
}

/// `value` with every entry whose key is one of `keys` removed, written here as the
/// independent answer each model is checked against.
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

/// Every `services/service-*/smithy-model/*.json` this workspace ships.
fn shipped_models() -> Vec<std::path::PathBuf> {
    let services = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("this crate sits under services/");
    let mut held = Vec::new();
    for entry in std::fs::read_dir(services).expect("services/ is readable") {
        let directory = entry
            .expect("an entry of services/")
            .path()
            .join("smithy-model");
        let Ok(models) = std::fs::read_dir(&directory) else {
            continue;
        };
        for model in models {
            let file = model.expect("an entry of a smithy-model/").path();
            if file.extension().is_some_and(|extension| extension == "json") {
                held.push(file);
            }
        }
    }
    held.sort();
    assert!(
        held.len() > 100,
        "expected the shipped models, got {} files",
        held.len()
    );
    held
}

#[test]
fn every_shipped_models_facts_only_copy_means_the_model_without_those_entries() {
    let keys = dropped();
    for model in shipped_models() {
        let case = model.display().to_string();
        let text = std::fs::read_to_string(&model).expect("a shipped model is readable");
        let copy = smithy_model_embed::without(&text, &keys)
            .unwrap_or_else(|error| panic!("case {case:?}: the model must be read: {error}"));
        let read: Value = serde_json::from_str(&copy)
            .unwrap_or_else(|error| panic!("case {case:?}: the copy must parse: {error}"));
        let expected = removed(
            &serde_json::from_str(&text).expect("a shipped model is a document"),
            &keys,
        );
        assert!(
            read == expected,
            "case {case:?}: expected the model without the dropped entries, got a copy that \
             differs"
        );
    }
}

#[test]
fn a_shipped_models_facts_only_copy_drops_the_prose_it_carries() {
    let keys = dropped();
    let mut carried = 0usize;
    for model in shipped_models() {
        let case = model.display().to_string();
        let text = std::fs::read_to_string(&model).expect("a shipped model is readable");
        let copy = smithy_model_embed::without(&text, &keys).expect("a shipped model is read");
        for key in &keys {
            let quoted = format!("\"{key}\":");
            if text.contains(&quoted) {
                carried += 1;
                assert!(
                    !copy.contains(&quoted),
                    "case {case:?}: expected no {key} entry in the copy"
                );
                assert!(
                    copy.len() < text.len(),
                    "case {case:?}: expected a copy smaller than the model's {} bytes, got {}",
                    text.len(),
                    copy.len()
                );
            }
        }
    }
    assert!(
        carried > 100,
        "expected the shipped models to carry dropped entries, got {carried} of them"
    );
}
