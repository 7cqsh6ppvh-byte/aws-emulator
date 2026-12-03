// SPDX-License-Identifier: CC0-1.0

//! What the build puts into this crate for the call seam to read: one copy of every service
//! model `state::execution::aws_api` holds, each carrying that model's WIRE FACTS and not its
//! prose.
//!
//! RULE: a Smithy model embedded for the facts a seam reads out of it carries every one of
//! those facts — each shape the model declares, with its type, its members and its traits —
//! and carries none of the entries nothing reads: the documentation written for a human
//! reader of the API, its examples, and the endpoint and smoke test cases a code generator is
//! given. So the copy that goes into the emulator's binary MEANS the service's own model
//! minus those entries, and is smaller than the file by the bytes they take.
//!
//! The copies themselves are the input, so every service the seam can call is a case of its
//! own — whichever protocol its model declares and whatever its size — rather than the few a
//! list here would name. Each copy is held against the model file that service's own crate
//! ships, which still carries the prose, so a fact lost on the way in fails here.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// Where the build writes the copies, and where this crate includes them from.
const EMBEDDED: &str = env!("OUT_DIR");

/// The entries the build drops, named by the crate that drops them.
fn dropped() -> Vec<&'static str> {
    smithy_model_embed::PROSE
        .iter()
        .chain(smithy_model_embed::TEST_CASES.iter())
        .copied()
        .collect()
}

/// `value` with every entry whose key is one of `keys` removed — the independent reading each
/// copy is held against.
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

/// Every embedded copy, as (the service's id, the copy's path, the path of the model file
/// that service's own crate ships).
fn embedded_copies() -> Vec<(String, PathBuf, PathBuf)> {
    let services = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("this crate sits under services/");
    let mut held = Vec::new();
    for entry in std::fs::read_dir(EMBEDDED).expect("the build's own directory is readable") {
        let copy = entry.expect("an entry of the build's directory").path();
        if copy.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let name = copy
            .file_name()
            .expect("a file has a name")
            .to_string_lossy()
            .into_owned();
        let id = name.trim_end_matches(".json").to_string();
        let model = services.join(format!("service-{id}/smithy-model/{name}"));
        held.push((id, copy, model));
    }
    held.sort();
    held
}

#[test]
fn every_embedded_copy_is_its_services_own_model_without_the_dropped_entries() {
    let keys = dropped();
    let copies = embedded_copies();
    assert!(
        copies.len() > 40,
        "expected one copy per service the seam calls, got {}",
        copies.len()
    );
    for (id, copy, model) in copies {
        let embedded = std::fs::read_to_string(&copy).expect("an embedded copy is readable");
        let shipped = std::fs::read_to_string(&model).unwrap_or_else(|error| {
            panic!(
                "case {id:?}: the model at {} must be the one embedded: {error}",
                model.display()
            )
        });
        let read: Value = serde_json::from_str(&embedded)
            .unwrap_or_else(|error| panic!("case {id:?}: the copy must parse: {error}"));
        let expected = removed(
            &serde_json::from_str(&shipped).expect("a shipped model is a document"),
            &keys,
        );
        assert!(
            read == expected,
            "case {id:?}: expected the service's own model without the dropped entries, got a \
             copy that differs"
        );
    }
}

#[test]
fn every_embedded_copy_carries_the_operations_and_errors_its_model_declares() {
    // The facts the seam reads out of a model are its shapes: which operations a client of
    // that service binds, and which error shapes it declares. They are counted here off both
    // documents, because a copy that parsed but lost shapes would still be a document.
    for (id, copy, model) in embedded_copies() {
        let embedded = std::fs::read_to_string(&copy).expect("an embedded copy is readable");
        let shipped = std::fs::read_to_string(&model).expect("a shipped model is readable");
        let of_kind = |text: &str, kind: &str| -> BTreeSet<String> {
            let document: Value = serde_json::from_str(text).expect("a document");
            let Some(shapes) = document.get("shapes").and_then(Value::as_object) else {
                return BTreeSet::new();
            };
            shapes
                .iter()
                .filter(|(_, shape)| shape.get("type").and_then(Value::as_str) == Some(kind))
                .map(|(shape_id, _)| shape_id.clone())
                .collect()
        };
        let operations = of_kind(&shipped, "operation");
        assert!(
            !operations.is_empty(),
            "case {id:?}: expected the shipped model to declare operations, got none"
        );
        assert_eq!(
            of_kind(&embedded, "operation"),
            operations,
            "case {id:?}: expected every operation the model declares"
        );
        assert_eq!(
            of_kind(&embedded, "structure"),
            of_kind(&shipped, "structure"),
            "case {id:?}: expected every structure the model declares"
        );
    }
}

#[test]
fn an_embedded_copy_carries_no_dropped_entry_and_is_smaller_for_it() {
    let keys = dropped();
    let mut smaller = 0usize;
    for (id, copy, model) in embedded_copies() {
        let embedded = std::fs::read_to_string(&copy).expect("an embedded copy is readable");
        let shipped = std::fs::read_to_string(&model).expect("a shipped model is readable");
        for key in &keys {
            let quoted = format!("\"{key}\":");
            assert!(
                !embedded.contains(&quoted),
                "case {id:?}: expected no {key} entry in the copy"
            );
        }
        if keys
            .iter()
            .any(|key| shipped.contains(&format!("\"{key}\":")))
        {
            assert!(
                embedded.len() < shipped.len(),
                "case {id:?}: expected a copy smaller than the model's {} bytes, got {}",
                shipped.len(),
                embedded.len()
            );
            smaller += 1;
        }
    }
    assert!(
        smaller > 40,
        "expected the embedded models to carry dropped entries, got {smaller} that do"
    );
}
