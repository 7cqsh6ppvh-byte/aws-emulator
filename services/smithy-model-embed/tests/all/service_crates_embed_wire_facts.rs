// SPDX-License-Identifier: CC0-1.0

//! The rule over every SERVICE CRATE of this workspace: what a crate puts into the binary
//! when it embeds a Smithy model.
//!
//! RULE under test: **a crate that reads a fact off a Smithy model at run time embeds that
//! model's FACTS — every shape it declares, with its type, its members and its wire traits —
//! and not the entries nothing in the crate reads: the documentation written for a human
//! reader of the API, its examples, its external links, and the endpoint and smoke test
//! cases a code generator is given.** Those entries are the bulk of a published AWS model,
//! and a crate that embedded the file itself would put them into the read-only data of
//! every binary it is linked into — including the one test target that links every service
//! of this workspace at once.
//!
//! So the embed goes through the build: a build script writes the facts-only copy into the
//! crate's own `OUT_DIR` ([`smithy_model_embed::embed`]) and the crate includes THAT, which
//! is what the first test reads off the source of every service crate rather than off a
//! list written here. The second and third tests drive the two sets a build hands that
//! function over the real corpus: the facts-only set, and the one a crate that reads a
//! member's own documented sentence keeps that entry with.
//!
//! The cases are every service crate this workspace ships and every model they embed — a
//! few kilobytes to several megabytes, every protocol — so a crate that embeds a model from
//! the source tree is a failing case whatever its service, and a crate that embeds none is
//! simply not a case.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// The overlay a crate ships beside its model, which is not the model the crate is
/// generated from: it is embedded unread, so that an edit to it is a change cargo sees.
const OVERLAY: &str = "local-additions.json";

/// What a crate's source spells to include a file.
const INCLUDE: &str = "include_str!";

/// What an include of the build's own copy names the directory it reads from.
const BUILD_DIRECTORY: &str = "env!(\"OUT_DIR\")";

/// Where a model sits inside the crate that ships it; an include naming this reads the
/// model FILE, prose and all.
const SHIPPED_DIRECTORY: &str = "smithy-model/";

/// `services/`, the directory every service crate of this workspace sits in.
fn services() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("this crate sits under services/")
        .to_path_buf()
}

/// Every crate directly under `services/`, sorted.
fn crate_directories() -> Vec<PathBuf> {
    let mut held: Vec<PathBuf> = std::fs::read_dir(services())
        .expect("services/ is readable")
        .map(|entry| entry.expect("an entry of services/").path())
        .filter(|path| path.join("Cargo.toml").is_file())
        .collect();
    held.sort();
    assert!(
        held.len() > 100,
        "expected the workspace's service crates, got {} directories",
        held.len()
    );
    held
}

/// The Smithy models `crate_dir` ships and is generated from, by file name — the overlay
/// left out, because nothing reads a fact off it.
fn models_of(crate_dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(crate_dir.join("smithy-model")) else {
        return Vec::new();
    };
    let mut held: Vec<String> = entries
        .map(|entry| entry.expect("an entry of a smithy-model/").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "json"))
        .filter_map(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()))
        .filter(|name| name != OVERLAY)
        .collect();
    held.sort();
    held
}

/// Every `.rs` file beneath `dir`, at any depth, sorted by path.
fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut held = Vec::new();
    for entry in entries {
        let path = entry.expect("an entry of a source directory").path();
        if path.is_dir() {
            held.extend(rust_files(&path));
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            held.push(path);
        }
    }
    held.sort();
    held
}

/// The text of each `include_str!` invocation in `source`: what stands between the macro's
/// name and the end of the item that holds it, which is where the included path is written.
fn includes(source: &str) -> Vec<&str> {
    source
        .match_indices(INCLUDE)
        .map(|(at, _)| {
            let rest = &source[at + INCLUDE.len()..];
            &rest[..rest.find(';').unwrap_or(rest.len())]
        })
        .collect()
}

#[test]
fn every_service_crate_embeds_its_model_through_the_builds_facts_only_copy() {
    let mut embeds = 0usize;
    for crate_dir in crate_directories() {
        let models = models_of(&crate_dir);
        if models.is_empty() {
            continue;
        }
        for file in rust_files(&crate_dir.join("src")) {
            let source = std::fs::read_to_string(&file).expect("a source file is readable");
            for include in includes(&source) {
                let Some(model) = models.iter().find(|model| include.contains(model.as_str()))
                else {
                    continue;
                };
                let case = format!("{} embedding {model}", file.display());
                embeds += 1;
                assert!(
                    include.contains(BUILD_DIRECTORY),
                    "case {case:?}: expected the include to read the build's facts-only copy \
                     from {BUILD_DIRECTORY}, got {include:?}"
                );
                assert!(
                    !include.contains(SHIPPED_DIRECTORY),
                    "case {case:?}: expected no include of the shipped model file, which \
                     carries the prose, got {include:?}"
                );
            }
        }
    }
    assert!(
        embeds > 20,
        "expected the crates that read a fact off their own model, got {embeds} embeds"
    );
}

/// `value` with every entry whose key is one of `keys` removed, written here as the
/// independent answer each copy is held against.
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

/// The shape ids `model` declares of `kind`.
fn shapes_of_kind(model: &Value, kind: &str) -> BTreeSet<String> {
    let Some(shapes) = model.get("shapes").and_then(Value::as_object) else {
        return BTreeSet::new();
    };
    shapes
        .iter()
        .filter(|(_, shape)| shape.get("type").and_then(Value::as_str) == Some(kind))
        .map(|(id, _)| id.clone())
        .collect()
}

/// Every model a service crate of this workspace ships and is generated from.
fn shipped_models() -> Vec<PathBuf> {
    let mut held = Vec::new();
    for crate_dir in crate_directories() {
        for model in models_of(&crate_dir) {
            held.push(crate_dir.join("smithy-model").join(model));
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
fn the_facts_only_set_keeps_every_shape_a_model_declares_and_drops_its_prose() {
    let keys = smithy_model_embed::dropped_for_wire_facts();
    for model in shipped_models() {
        let case = model.display().to_string();
        let text = std::fs::read_to_string(&model).expect("a shipped model is readable");
        let shipped: Value = serde_json::from_str(&text).expect("a shipped model is a document");
        let copy = smithy_model_embed::without(&text, &keys)
            .unwrap_or_else(|error| panic!("case {case:?}: the model must be read: {error}"));
        let read: Value = serde_json::from_str(&copy)
            .unwrap_or_else(|error| panic!("case {case:?}: the copy must parse: {error}"));

        assert!(
            read == removed(&shipped, &keys),
            "case {case:?}: expected the model without the dropped entries, got a copy that \
             differs"
        );
        // The facts: WHICH shapes the model declares, of each kind a request is bound by.
        for kind in ["operation", "structure", "union", "enum", "list", "map"] {
            assert_eq!(
                shapes_of_kind(&read, kind),
                shapes_of_kind(&shipped, kind),
                "case {case:?}: expected every {kind} the model declares"
            );
        }
        for key in &keys {
            let quoted = format!("\"{key}\":");
            if text.contains(&quoted) {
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
}

#[test]
fn the_set_that_keeps_documentation_drops_everything_else_the_facts_only_set_drops() {
    let facts_only = smithy_model_embed::dropped_for_wire_facts();
    let kept = smithy_model_embed::dropped_keeping_documentation();
    assert_eq!(
        kept.iter()
            .chain(std::iter::once(&smithy_model_embed::DOCUMENTATION))
            .copied()
            .collect::<BTreeSet<&str>>(),
        facts_only.iter().copied().collect::<BTreeSet<&str>>(),
        "expected the two sets to differ only in the documentation entry, got {kept:?} against \
         {facts_only:?}"
    );

    let mut documented = 0usize;
    for model in shipped_models() {
        let case = model.display().to_string();
        let text = std::fs::read_to_string(&model).expect("a shipped model is readable");
        let copy = smithy_model_embed::without(&text, &kept)
            .unwrap_or_else(|error| panic!("case {case:?}: the model must be read: {error}"));
        let documentation = format!("\"{}\":", smithy_model_embed::DOCUMENTATION);
        if text.contains(&documentation) {
            documented += 1;
            assert!(
                copy.contains(&documentation),
                "case {case:?}: expected the documentation entries kept"
            );
        }
        for key in &kept {
            assert!(
                !copy.contains(&format!("\"{key}\":")),
                "case {case:?}: expected no {key} entry in the copy"
            );
        }
    }
    assert!(
        documented > 100,
        "expected the shipped models to document their shapes, got {documented} that do"
    );
}
