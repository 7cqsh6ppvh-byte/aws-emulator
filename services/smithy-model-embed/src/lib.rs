// SPDX-License-Identifier: CC0-1.0

//! Put a Smithy model into a crate's build carrying only the facts its code reads.
//!
//! A service crate that answers from another service's model embeds that model's JSON with
//! `include_str!`, which puts every byte of the file into the emulator's read-only data —
//! including the trait entries that are prose for a human reader of the API (an operation's
//! documentation, its examples) and the ones that are test material for a code generator
//! (the endpoint and smoke test cases). Nothing serving a request reads any of them, so a
//! build that embeds them pays megabytes of binary for text no call consults.
//!
//! [`embed`] is the build-script side: it reads a model, drops the entries named, and writes
//! the copy into `OUT_DIR` for the crate to `include_str!` instead. [`without`] is the
//! removal itself, made through the same JSON implementation the emulator parses a model
//! with (`serde_json`), so the copy is the model's own document — every shape, every member
//! and every other trait of it, read and written by the reader's own parser — with those
//! entries gone.

use serde_json::Value;
use std::path::{Path, PathBuf};

/// The trait entries of a Smithy model that are PROSE: written for a human reader of the
/// API, carrying no fact about the wire.
pub const PROSE: [&str; 3] = [
    "smithy.api#documentation",
    "smithy.api#examples",
    "smithy.api#externalDocumentation",
];

/// The trait entries of a Smithy model that hold TEST MATERIAL for a code generator: cases
/// stating what a generated client should resolve or send, rather than anything a served
/// request is answered from.
pub const TEST_CASES: [&str; 2] = ["smithy.rules#endpointTests", "smithy.test#smokeTests"];

/// The entry of [`PROSE`] that a service's own code can still have a reader for: the
/// documentation a shape or a member carries, which some models state a WIRE rule in (the
/// unit a `@length` bound counts in, for one) and nowhere else.
pub const DOCUMENTATION: &str = "smithy.api#documentation";

/// Every entry a crate embedding a model for its WIRE FACTS has no reader for: the prose
/// written for a human reader of the API, and the code generator's test cases.
///
/// This is the set to hand [`embed`] from a build script, so what goes into the binary is
/// the model's facts and not the megabytes of text no served request consults.
#[must_use]
pub fn dropped_for_wire_facts() -> Vec<&'static str> {
    PROSE.iter().chain(TEST_CASES.iter()).copied().collect()
}

/// [`dropped_for_wire_facts`] without [`DOCUMENTATION`]: the set for a crate that reads a
/// documented sentence off its own model, so that entry has a reader and stays.
#[must_use]
pub fn dropped_keeping_documentation() -> Vec<&'static str> {
    dropped_for_wire_facts()
        .into_iter()
        .filter(|key| *key != DOCUMENTATION)
        .collect()
}

/// Write the WIRE FACTS of `model` into `OUT_DIR`, under the model file's own name, for a
/// crate that includes the copy from there by that name.
///
/// The whole build-script side of the rule for the common case — a crate that reads a wire
/// trait off its own model and nothing else out of it. Where the copy lands is the model
/// file's own name under `OUT_DIR`, which is what the including crate spells, so there is no
/// path to carry back.
///
/// # Panics
///
/// As [`embed`] does: when the model cannot be read or parsed, when `OUT_DIR` is unset, or
/// when the copy cannot be written.
pub fn embed_wire_facts(model: &Path) {
    let _written = embed(model, &dropped_for_wire_facts());
}

/// [`embed_wire_facts`] for a crate that reads a documented sentence off its own model, so
/// [`DOCUMENTATION`] has a reader there and is kept.
///
/// # Panics
///
/// As [`embed_wire_facts`] does.
pub fn embed_wire_facts_and_documentation(model: &Path) {
    let _written = embed(model, &dropped_keeping_documentation());
}

/// Write `model`'s copy without the entries `keys` names into `OUT_DIR`, under the model
/// file's own name, and answer where it was written — the path for the crate to
/// `include_str!`.
///
/// The read is declared to cargo, so a change to the model rebuilds the crate that embeds
/// it; a model that cannot be read, or that is not a JSON document, fails the BUILD — as a
/// missing `include_str!` target would — rather than leaving a crate holding nothing.
///
/// # Panics
///
/// When `model` cannot be read or parsed, when `OUT_DIR` is unset (so this is not a build
/// script), or when the copy cannot be written.
#[must_use]
pub fn embed(model: &Path, keys: &[&str]) -> PathBuf {
    println!("cargo:rerun-if-changed={}", model.display());
    let text = std::fs::read_to_string(model).unwrap_or_else(|error| {
        panic!(
            "the Smithy model embedded from {} must be readable: {error}",
            model.display()
        )
    });
    let copy = without(&text, keys).unwrap_or_else(|error| {
        panic!(
            "the Smithy model embedded from {} must be a JSON document: {error}",
            model.display()
        )
    });
    let name = model
        .file_name()
        .unwrap_or_else(|| panic!("{} names a model file", model.display()));
    let written = PathBuf::from(std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join(name);
    std::fs::write(&written, copy).unwrap_or_else(|error| {
        panic!(
            "the facts-only copy of {} must be written to {}: {error}",
            model.display(),
            written.display()
        )
    });
    written
}

/// `model` with every object entry whose KEY is one of `keys` removed, wherever in the
/// document it is held.
///
/// An entry is removed whole — its key and its value, however deeply that value nests — and
/// nothing else about the document changes: it is parsed and written back by the same
/// implementation that reads it at run time, so what a caller embeds carries every fact the
/// model states.
///
/// # Errors
///
/// When `model` is not a JSON document.
pub fn without(model: &str, keys: &[&str]) -> Result<String, serde_json::Error> {
    let mut document: Value = serde_json::from_str(model)?;
    drop_entries(&mut document, keys);
    serde_json::to_string(&document)
}

/// Remove every entry of `value`, and of everything held under it, whose key is one of
/// `keys`.
fn drop_entries(value: &mut Value, keys: &[&str]) {
    match value {
        Value::Object(members) => {
            members.retain(|name, _| !keys.contains(&name.as_str()));
            for held in members.values_mut() {
                drop_entries(held, keys);
            }
        }
        Value::Array(held) => {
            for one in held.iter_mut() {
                drop_entries(one, keys);
            }
        }
        _ => {}
    }
}
