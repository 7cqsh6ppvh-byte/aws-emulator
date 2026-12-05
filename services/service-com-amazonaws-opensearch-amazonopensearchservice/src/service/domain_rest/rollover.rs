// SPDX-License-Identifier: CC0-1.0

//! The ROLLOVER API: `POST /{alias}/_rollover[/{new-index}]`, which "creates a new index for
//! a rollover target when the target's existing index meets a condition you provide".
//!
//! What it moves is the WRITE ALIAS: the alias the path names keeps pointing at the index it
//! pointed at — which stays readable — and the writes that address it land in the new
//! backing index from the rollover on, which is the one thing the API is for
//! ([`super::aliases`], [`crate::state::Domain::write_index`]). The new index is created
//! through the data plane's own create, so it carries what an index template gives it and
//! what the request's own body names, exactly as a client creating it would get.
//!
//! The name of the new index is the request's own where it names one, and otherwise the one
//! the engine derives from the old index: an index whose name ends in a number is rolled onto
//! the NEXT number, zero-padded to the width the engine pads to, and an index whose name does
//! not is refused — that pattern is what makes the series a rollover advances.
//!
//! The CONDITIONS a request may carry are what decides whether the rollover happens at all:
//! "the rollover occurs when one or more conditions are met", so a request carrying none
//! rolls over and one whose conditions the old index does not meet answers
//! `rolled_over: false` and creates nothing.

use aws_smithy_runtime_api::http::Response as RtResponse;
use serde_json::{json, Map, Value};

use crate::state::{self, fgac, ingest, Domain};

use super::{error, guarded, index_not_found, ok, wrong_method, Request};

/// The member a request carries the conditions the rollover is taken under in.
const CONDITIONS: &str = "conditions";

/// The conditions the engine's rollover registers, each read off what the index holds
/// ([`met`]): how many documents the index holds, how many its busiest primary shard holds,
/// the bytes of each, and how long the index has existed. A condition outside this set is
/// one the engine does not register.
const MAX_DOCS: &str = "max_docs";

/// See [`MAX_DOCS`].
const MAX_PRIMARY_SHARD_DOCS: &str = "max_primary_shard_docs";

/// See [`MAX_DOCS`].
const MAX_SIZE: &str = "max_size";

/// See [`MAX_DOCS`].
const MAX_PRIMARY_SHARD_SIZE: &str = "max_primary_shard_size";

/// See [`MAX_DOCS`].
const MAX_AGE: &str = "max_age";

/// The parameter a request asks for a SIMULATION with: the conditions are evaluated and
/// reported, and nothing is written.
const DRY_RUN: &str = "dry_run";

/// The member the answer reports whether the rollover happened in, and the two indexes it
/// names.
const ROLLED_OVER: &str = "rolled_over";

/// `POST /{target}/_rollover`, and the form whose last segment names the new index.
pub(super) fn rollover_request(
    domain: &mut Domain,
    request: &Request<'_>,
    target: &str,
    named: Option<&str>,
) -> RtResponse {
    match request.method {
        "POST" => guarded(domain, request, fgac::ACTION_ROLLOVER, |domain| {
            rolled(domain, request, target, named)
        }),
        _ => wrong_method(request, "POST"),
    }
}

/// Advance `target` onto its next backing index, if the conditions the request carries are
/// met.
fn rolled(
    domain: &mut Domain,
    request: &Request<'_>,
    target: &str,
    named: Option<&str>,
) -> RtResponse {
    let body = match request.json() {
        Ok(body) => body.unwrap_or_else(|| json!({})),
        Err(refusal) => return *refusal,
    };
    // A rollover is of an ALIAS: an index addressed by its own name is no rollover target,
    // which is what the engine states rather than making a series out of one index.
    if domain.indexes.contains_key(target) {
        return error(
            400,
            ingest::ILLEGAL_ARGUMENT_EXCEPTION,
            "rollover target is a [concrete index] but one of [alias,data stream] was expected",
        );
    }
    // Which index the target is WRITTEN through is the one that rolls over: the rollover is
    // of the write side of the alias, resolved by the one resolution every write of this
    // surface resolves it with ([`state::Domain::write_index`]).
    let old_index = match domain.write_index(target) {
        Ok(old_index) => old_index,
        Err(pointed) if pointed.is_empty() => return index_not_found(target),
        Err(_) => {
            return error(
                400,
                ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                &format!("rollover target [{target}] does not point to a write index"),
            )
        }
    };
    let new_index = match named {
        Some(named) => named.to_string(),
        None => match next_in_series(&old_index) {
            Ok(new_index) => new_index,
            Err(refusal) => return *refusal,
        },
    };
    // "dry_run: if true, checks whether the current index meets the conditions and returns
    // the conditions it evaluated WITHOUT performing the rollover" — so the parameter decides
    // whether this call may write anything at all, read before anything is.
    let simulated = match super::requested_flag(request, DRY_RUN, false) {
        Ok(simulated) => simulated,
        Err(refusal) => return *refusal,
    };
    let conditions = match met(domain, &old_index, &body, request.at) {
        Ok(conditions) => conditions,
        Err(refusal) => return *refusal,
    };
    // "The rollover occurs when one or more of the conditions are met": a request carrying
    // none rolls over, which is what an empty set of conditions asks for.
    let rolls = conditions.is_empty() || conditions.values().any(|met| met == &Value::Bool(true));
    let answer = |rolled: bool| {
        json!({
            "acknowledged": rolled,
            "shards_acknowledged": rolled,
            "old_index": old_index,
            "new_index": new_index,
            ROLLED_OVER: rolled,
            DRY_RUN: simulated,
            CONDITIONS: Value::Object(conditions.clone()),
        })
    };
    if !rolls || simulated {
        // "If the conditions are not met, the rollover does not occur", and a DRY RUN never
        // performs one: either way nothing is created and the alias is left exactly where it
        // was, with the conditions this call evaluated reported back.
        return ok(&answer(false));
    }
    // The new backing index is created through this surface's own create, so it carries what
    // a matching index template gives it and whatever the request's body named beside the
    // conditions — the same index a client creating it by hand would get.
    let declared = rendered_create(&body);
    let slice = request.slice(vec![new_index.clone()], "", &declared);
    let created = super::create_index(domain, &slice, &new_index);
    request.absorb(slice);
    if created.status().as_u16() != 200 {
        return created;
    }
    if let Err(refusal) = advanced(domain, target, &old_index, &new_index) {
        return *refusal;
    }
    ok(&answer(true))
}

/// Move the write side of `target` from `old_index` onto `new_index`.
///
/// "the alias points to the new index" for writes: the new index becomes the one a write
/// through the alias lands in, and the old one keeps the alias — marked as no longer the
/// write index — so a read through the alias still reads the documents it already held,
/// which is what the alias form of a rollover is for. A target that pointed at one index
/// without marking it as the write index is advanced the same way, since what the rollover
/// changes is which index takes the writes.
fn advanced(
    domain: &mut Domain,
    target: &str,
    old_index: &str,
    new_index: &str,
) -> Result<(), Box<RtResponse>> {
    let declared = domain
        .indexes
        .get(old_index)
        .and_then(|index| index.aliases.get(target))
        .map(|alias| alias.definition.clone())
        .unwrap_or_else(|| json!({}));
    if let Some(index) = domain.indexes.get_mut(old_index) {
        if let Some(alias) = index.aliases.get_mut(target) {
            alias.is_write_index = Some(false);
        }
    }
    let Some(index) = domain.indexes.get_mut(new_index) else {
        return Err(Box::new(index_not_found(new_index)));
    };
    index.aliases.insert(
        target.to_string(),
        state::IndexAlias {
            alias: target.to_string(),
            is_write_index: Some(true),
            // What the alias declared — its filter, its routing — travels with it onto the
            // index it now writes through, because it is the same alias.
            definition: declared,
        },
    );
    Ok(())
}

/// Whether each condition the request carries is MET by the old index, as the answer reports
/// them: one member per condition, named `[<condition>: <value>]` the way the engine names
/// it, and `true` where the index meets it.
///
/// EVERY condition the engine's rollover takes is evaluated, each from what the index itself
/// holds — the documents it holds and the bytes they occupy, over the whole index and over
/// its busiest primary shard ([`Held`]), and how long the index has existed
/// ([`state::Index::created_at`]). A condition the engine does not register, and a value
/// that is no value for the condition it is written under, refuse the request: the
/// conditions are what decides whether the rollover happens at all, so one this surface
/// could not read would be a rollover performed on a rule nobody evaluated.
fn met(
    domain: &Domain,
    old_index: &str,
    body: &Value,
    now: ::std::time::SystemTime,
) -> Result<Map<String, Value>, Box<RtResponse>> {
    let mut reported = Map::new();
    let Some(asked) = body.get(CONDITIONS).and_then(Value::as_object) else {
        return Ok(reported);
    };
    let Some(index) = domain.indexes.get(old_index) else {
        return Err(Box::new(index_not_found(old_index)));
    };
    let held = Held::of(index);
    let age = now
        .duration_since(index.created_at)
        .unwrap_or_default();
    for (condition, asked) in asked {
        let written = super::scalar_text(asked);
        let met = match condition.as_str() {
            // The two COUNT conditions: the documents the index holds, and the documents on
            // the one primary shard holding the most of them.
            MAX_DOCS => counted(&written, condition)? <= held.documents,
            MAX_PRIMARY_SHARD_DOCS => counted(&written, condition)? <= held.shard_documents,
            // The two SIZE conditions, read as the engine reads a byte-size value
            // ([`state::engine_bytes`]) over the bytes the index's documents occupy.
            MAX_SIZE => sized(&written, condition)? <= held.bytes,
            MAX_PRIMARY_SHARD_SIZE => sized(&written, condition)? <= held.shard_bytes,
            // The AGE condition, read as the engine reads a time value over how long the
            // index has existed.
            MAX_AGE => match state::engine_duration(&written) {
                Some(span) => span <= age,
                None => return Err(unreadable(condition, &written)),
            },
            _ => {
                return Err(Box::new(error(
                    400,
                    ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                    &format!("unknown condition [{condition}]"),
                )))
            }
        };
        reported.insert(format!("[{condition}: {written}]"), Value::Bool(met));
    }
    Ok(reported)
}

/// The count a COUNT condition names, or the engine's refusal of a value that is no count.
fn counted(written: &str, condition: &str) -> Result<u64, Box<RtResponse>> {
    written
        .parse::<u64>()
        .map_err(|_| unreadable(condition, written))
}

/// The byte count a SIZE condition names, read as the engine reads a byte-size value.
fn sized(written: &str, condition: &str) -> Result<u64, Box<RtResponse>> {
    state::engine_bytes(written).ok_or_else(|| unreadable(condition, written))
}

/// The engine's refusal of a value that is no value for the condition it was written under.
fn unreadable(condition: &str, written: &str) -> Box<RtResponse> {
    Box::new(error(
        400,
        ingest::ILLEGAL_ARGUMENT_EXCEPTION,
        &format!("failed to parse setting [{condition}] with value [{written}]"),
    ))
}

/// What the index HOLDS, as the conditions read it: the documents it holds and the bytes
/// those documents occupy, over the whole index and over the one PRIMARY SHARD holding the
/// most of each.
///
/// Per shard as well as per index because two of the engine's conditions are about a primary
/// shard rather than the index: which shard a document sits on is the index's own routing
/// ([`state::Index::routed_shard`]), the same arithmetic every reader of this cluster's
/// shard allocation uses.
#[derive(Debug, Default, Clone, Copy)]
struct Held {
    documents: u64,
    bytes: u64,
    shard_documents: u64,
    shard_bytes: u64,
}

impl Held {
    /// What `index` holds, counted once over its documents.
    fn of(index: &state::Index) -> Self {
        let mut per_shard: ::std::collections::BTreeMap<i64, (u64, u64)> =
            ::std::collections::BTreeMap::new();
        let mut held = Self::default();
        for document in index.documents.values() {
            // The bytes the document occupies are the bytes it is held as, which is what
            // this cluster's store of it is.
            let bytes = ::serde_json::to_vec(&document.source)
                .map_or(0, |rendered| u64::try_from(rendered.len()).unwrap_or(u64::MAX));
            held.documents = held.documents.saturating_add(1);
            held.bytes = held.bytes.saturating_add(bytes);
            let at = index.routed_shard(document.routing.as_deref().unwrap_or(&document.id));
            let shard = per_shard.entry(at).or_insert((0, 0));
            shard.0 = shard.0.saturating_add(1);
            shard.1 = shard.1.saturating_add(bytes);
        }
        for (documents, bytes) in per_shard.into_values() {
            held.shard_documents = held.shard_documents.max(documents);
            held.shard_bytes = held.shard_bytes.max(bytes);
        }
        held
    }
}

/// The name the index after `old_index` in its series has: the number its name ends in,
/// advanced by one and zero-padded to the width the engine pads a generated name to.
///
/// "the new index name is the old index name with its numeric suffix incremented": an index
/// whose name does not end in a number is no series, and the engine refuses to roll it over
/// rather than inventing a name for it.
fn next_in_series(old_index: &str) -> Result<String, Box<RtResponse>> {
    let digits = old_index
        .rfind(|character: char| !character.is_ascii_digit())
        .map_or(0, |at| at.saturating_add(1));
    let suffix = old_index.get(digits..).unwrap_or_default();
    let stem = old_index.get(..digits).unwrap_or_default();
    // The series is `<name>-<number>`: the number has to be there, and the separator before
    // it is what makes the rest of the name the series' own.
    if suffix.is_empty() || !stem.ends_with('-') {
        return Err(Box::new(error(
            400,
            ingest::ILLEGAL_ARGUMENT_EXCEPTION,
            &format!("index name [{old_index}] does not match pattern '^.*-\\d+$'"),
        )));
    }
    let Ok(number) = suffix.parse::<u64>() else {
        return Err(Box::new(error(
            400,
            ingest::ILLEGAL_ARGUMENT_EXCEPTION,
            &format!("index name [{old_index}] does not match pattern '^.*-\\d+$'"),
        )));
    };
    // The generated name is padded to the width the engine generates one at, and a series
    // already wider than that keeps its own width.
    let width = suffix.len().max(GENERATED_NAME_DIGITS);
    Ok(format!(
        "{stem}{:0width$}",
        number.saturating_add(1),
        width = width
    ))
}

/// How many digits the engine pads a generated backing-index name to —
/// `<name>-000001`, the width its own rollover generates.
const GENERATED_NAME_DIGITS: usize = 6;

/// The body the new index is CREATED with: what the rollover request carried, with the
/// members that are about the rollover itself left off — the conditions it was taken under
/// are no part of the index's own configuration.
fn rendered_create(body: &Value) -> Vec<u8> {
    let mut created = body.as_object().cloned().unwrap_or_else(Map::new);
    created.remove(CONDITIONS);
    ::serde_json::to_vec(&Value::Object(created)).unwrap_or_default()
}
