// SPDX-License-Identifier: CC0-1.0

//! The data plane's MULTI-GET API: `GET`/`POST /_mget` and `GET`/`POST /{index}/_mget` —
//! the documents one request reads by id.
//!
//! The body names what to read in one of two forms: `docs`, an array of addresses each
//! naming its own `_index` and `_id`, and `ids`, an array of ids read from the index the
//! path named. The answer is HTTP 200 whatever each address resolved to, carrying a `docs`
//! array with ONE entry per address IN REQUEST ORDER — every entry exactly what a
//! single-document read of that address answers ([`super::document_read`], the one reading
//! both paths go through, so a document read in a batch carries the same version, sequence
//! number and source narrowing as one read on its own), with the condition that stopped a
//! read being answered carried as that entry's own `error` rather than refusing the whole
//! request.
//!
//! A body that names NEITHER form names no document to get, which is the one failure the
//! whole request earns: there is no entry to report it against, so the request is refused
//! with the engine's own validation envelope.
//!
//! The IAM decision is the request's, taken once at this plane's front door against the
//! resource the path addresses; the CLUSTER's own decision is taken here, for the action the
//! engine registers multi-get under ([`fgac::ACTION_MULTI_GET`]), and each document is then
//! narrowed by what the caller's roles let it SEE of that index exactly as a single read is.
//!
//! What ONE request can make this plane do is bounded on every axis the caller chooses: the
//! ADDRESSES it may read ([`MAX_MULTI_GET_DOCUMENTS`], beside the byte bound every body of
//! this surface carries, `super::MAX_REQUEST_BODY_BYTES`), the BYTES the answer may come to
//! over all of them ([`MAX_ANSWER_BYTES`]), the field PATTERNS one address may narrow its
//! source with and the length of one of them ([`MAX_SOURCE_PATTERNS`],
//! [`MAX_SOURCE_PATTERN_CHARACTERS`]), and the PRODUCT of the patterns and the documents they
//! are matched against over the whole request ([`MAX_SOURCE_NARROWING_WORK`], charged inside
//! the walk because this plane serves synchronously while this service's store is held).

use aws_smithy_runtime_api::http::Response as RtResponse;
use serde_json::{json, Value};

use crate::state::{self, fgac, ingest, Domain};

use super::{error, guarded, ok, wrong_method, Read, Refusal, Request};

/// The member a body names an array of ADDRESSES under.
const DOCS: &str = "docs";

/// The member a body names an array of IDS under, read from the index the path named.
const IDS: &str = "ids";

/// The members one address may carry, as the engine's own multi-get parse reads them: the
/// index and the id it addresses, the routing it would be read on, the stored fields and
/// the version it asks about, and the source filter to narrow the document with — in both
/// the underscore-prefixed and the bare spelling the engine accepts for each.
///
/// A member outside this set is refused rather than dropped, for the reason the search body
/// refuses one ([`super::search`]): a misspelled member silently dropped would answer the
/// read the caller did NOT write.
const ADDRESS_MEMBERS: [&str; 11] = [
    INDEX,
    ID,
    SOURCE,
    "_type",
    "routing",
    "_routing",
    "stored_fields",
    "version",
    "_version",
    "version_type",
    "_version_type",
];

/// The member of an address naming the index to read from, which the path's own index
/// defaults.
const INDEX: &str = "_index";

/// The member of an address naming the document to read.
const ID: &str = "_id";

/// The member of an address narrowing the SOURCE the entry reports.
const SOURCE: &str = "_source";

/// The members a `_source` object names its two pattern lists with, in both spellings the
/// engine accepts.
const SOURCE_INCLUDES: [&str; 2] = ["includes", "include"];

/// See [`SOURCE_INCLUDES`].
const SOURCE_EXCLUDES: [&str; 2] = ["excludes", "exclude"];

/// The prefix a field-pattern rule carries to EXCLUDE what it names, which is how
/// [`state::fgac_permissions::visible_source`] — the one narrowing of a document's source in
/// this crate — spells an exclusion.
const EXCLUDED: &str = "~";

/// The engine's error type for a request whose own members it validates before acting.
const ACTION_REQUEST_VALIDATION_EXCEPTION: &str = "action_request_validation_exception";

/// The most addresses ONE multi-get request may read.
///
/// The emulator's OWN bound on the work one request does, stated for the reason the bulk
/// stream's is ([`super::bulk`]): each address is a read of its own and the answer holds an
/// entry per address in this process's heap. The request body is bounded as every body of
/// this surface is ([`super::MAX_REQUEST_BODY_BYTES`]), so this bounds the ADDRESSES a body
/// within that could name rather than the bytes again.
const MAX_MULTI_GET_DOCUMENTS: usize = 10_000;

/// The most bytes the whole answer may carry, over every entry.
///
/// The emulator's OWN bound, stated for the reason `super::msearch`'s `MAX_ANSWER_BYTES` is:
/// the addresses are the caller's, each of them is answered with a document of up to
/// [`ingest::MAX_DOCUMENT_BYTES`], and nothing stops a body naming one such document under
/// every address it carries — so without this the bytes a small body is answered with would
/// be that ceiling times a count the body chose, held in this process's heap. The ceiling is
/// a multiple of what ONE document may run to, so a batch of ordinary documents is answered
/// and an amplifying one is refused.
///
/// It is charged as each entry is built, before that entry joins the answer, because this
/// plane serves synchronously while this service's store is held: a request past the ceiling
/// is refused rather than answered with the entries that fitted.
const MAX_ANSWER_BYTES: usize = 64 * ingest::MAX_DOCUMENT_BYTES;

/// The most field patterns ONE address may narrow its source with.
///
/// The emulator's OWN bound, and the one this surface already holds a caller-named field-set
/// to on its other read path: `super::search`'s `MAX_HIGHLIGHT_FIELDS`. Each pattern is
/// matched against every member of the document the entry reports, so the patterns NAMED are
/// one factor of that matching.
const MAX_SOURCE_PATTERNS: usize = 32;

/// The most characters ONE such pattern may carry — the other factor of one match, bounded
/// for the reason `super::search`'s `MAX_FIELD_PATTERN_CHARACTERS` bounds the same thing: a
/// pattern costs its own length per candidate member.
const MAX_SOURCE_PATTERN_CHARACTERS: usize = 256;

/// How much source NARROWING one multi-get request may cost, in (pattern x document
/// character) units summed over every address it reads.
///
/// The two bounds above cap what ONE address may ask; this caps the PRODUCT the whole
/// request asks for — the factor neither of them reaches, since the addresses are the
/// caller's too — and it is the ceiling this surface already holds caller-driven matching
/// work to over one request (`super::template_patterns`'s `MAX_OVERLAP_WORK`). It is charged
/// inside the per-address walk, before each narrowing runs, because this plane serves
/// synchronously while this service's store is held: a request past the budget is refused
/// rather than served slowly.
const MAX_SOURCE_NARROWING_WORK: usize = 16_000_000;

/// One address the request reads, as the parse read it.
struct Address {
    /// The index it addresses: its own `_index`, or the one the path named; empty where
    /// neither named one, which is what the validation below refuses.
    index_name: String,
    /// The document id it addresses, empty where the address named none.
    id: String,
    /// What it asks of the SOURCE the entry reports, as the field-pattern rules
    /// [`state::fgac_permissions::visible_source`] takes, and `None` where it asked for the
    /// whole source.
    source: SourceAsked,
}

/// What one address asks of the source the entry it earns reports.
enum SourceAsked {
    /// The whole source, which is what an address that asks nothing of it gets.
    Whole,
    /// No source at all (`"_source": false`).
    None,
    /// The source narrowed to what these field-pattern rules leave visible.
    Narrowed(Vec<String>),
}

/// `GET`/`POST /_mget`, and the index-scoped form whose path names the index an address
/// that names none is read from.
pub(super) fn multi_get_request(
    domain: &mut Domain,
    request: &Request<'_>,
    default_index: Option<&str>,
    files: &state::analysis::PackageFiles,
) -> RtResponse {
    match request.method {
        "GET" | "POST" => guarded(domain, request, fgac::ACTION_MULTI_GET, |domain| {
            multi_get(domain, request, default_index, files)
        }),
        _ => wrong_method(request, "GET, POST"),
    }
}

/// Read every address the body names, in the order it names them.
fn multi_get(
    domain: &Domain,
    request: &Request<'_>,
    default_index: Option<&str>,
    files: &state::analysis::PackageFiles,
) -> RtResponse {
    let addresses = match parse(request, default_index) {
        Ok(addresses) => addresses,
        Err(refusal) => return *refusal,
    };
    // What NARROWING the rest of this request may still cost ([`MAX_SOURCE_NARROWING_WORK`]),
    // charged by each address before it narrows anything, so one request cannot hold this
    // service's store for work no bound reaches.
    let mut budget = MAX_SOURCE_NARROWING_WORK;
    // What the ANSWER has cost so far ([`MAX_ANSWER_BYTES`]), charged by each entry as it is
    // built, so one body cannot be answered with more document bytes than this plane holds.
    let mut answered = 0_usize;
    let mut docs: Vec<Value> = Vec::new();
    for address in &addresses {
        match entry(domain, request, address, files, &mut budget) {
            Ok(entry) => {
                answered = answered.saturating_add(super::rendered_bytes(&entry));
                if answered > MAX_ANSWER_BYTES {
                    return error(
                        400,
                        ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                        &format!(
                            "a multi get request answers at most {MAX_ANSWER_BYTES} bytes over \
                             at most {MAX_MULTI_GET_DOCUMENTS} documents"
                        ),
                    );
                }
                docs.push(entry);
            }
            Err(refusal) => return *refusal,
        }
    }
    ok(&json!({ DOCS: docs }))
}

/// The entry ONE address earns: the document view a single read of it answers, or the
/// condition that stopped one being answered, as this entry's own `error`.
///
/// `budget` is what the REQUEST may still spend narrowing sources
/// ([`MAX_SOURCE_NARROWING_WORK`]); an address whose narrowing would cost more than is left
/// refuses the whole request rather than being served in part.
fn entry(
    domain: &Domain,
    request: &Request<'_>,
    address: &Address,
    files: &state::analysis::PackageFiles,
    budget: &mut usize,
) -> Result<Value, Box<RtResponse>> {
    // An address naming an ALIAS reads the index that alias names, through the same
    // resolution a single read goes through.
    let held = super::read_index_name(domain, &address.index_name, &address.id);
    let index_name = held.as_deref().unwrap_or(&address.index_name);
    Ok(
        match super::document_read(domain, request, index_name, &address.id, files) {
            Read::Found(view) => narrowed(view, &address.source, budget)?,
            Read::Missing(view) => view,
            Read::NoIndex => failed(
                index_name,
                &address.id,
                &Refusal::of_index_not_found(index_name),
            ),
            Read::Blocked(refusal) => failed(index_name, &address.id, &refusal),
            // A CLOSED index answers no document of the batch, and the entry carries that
            // refusal the way every other per-document failure is carried.
            Read::Closed => failed(
                index_name,
                &address.id,
                &Refusal::of_closed_index(index_name),
            ),
        },
    )
}

/// The entry an address whose read was refused earns: the address it named and the refusal
/// as its own `error`, which is how the engine reports a failure of ONE document of a batch
/// — the answer is 200 and the entry carries what stopped it.
///
/// The refusal is stated through [`Refusal::failure_error`], which renders the condition the
/// way the engine renders a failure in full — the exception's type, its reason and the
/// metadata naming the resource it is about, with the `root_cause` array repeating them — so
/// a client attributes a failed address from the structured members rather than from the
/// reason sentence, and a multi-get entry cannot word a condition differently from a bulk
/// item ([`Refusal::item_error`], the members both carry).
fn failed(index_name: &str, id: &str, refusal: &Refusal) -> Value {
    json!({ INDEX: index_name, ID: id, "error": refusal.failure_error() })
}

/// `view` with the source narrowed to what the address asked for.
///
/// The narrowing is [`state::fgac_permissions::visible_source`]'s, this crate's ONE
/// narrowing of a document's source by field patterns, so the patterns an address names and
/// the ones a role's field-level security names are applied the same way — and they compose:
/// what the roles hide is already out of `view` by the time this runs.
///
/// What one narrowing COSTS is the patterns named times the document it matches them
/// against, so that product is charged against the request's budget BEFORE the narrowing
/// runs, and a request that cannot pay is refused ([`MAX_SOURCE_NARROWING_WORK`]).
fn narrowed(
    mut view: Value,
    asked: &SourceAsked,
    budget: &mut usize,
) -> Result<Value, Box<RtResponse>> {
    let Some(members) = view.as_object_mut() else {
        return Ok(view);
    };
    match asked {
        SourceAsked::Whole => {}
        SourceAsked::None => {
            members.remove(SOURCE);
        }
        SourceAsked::Narrowed(rules) => {
            if let Some(source) = members.get(SOURCE) {
                let cost = rules
                    .len()
                    .saturating_mul(super::rendered_bytes(source).max(1));
                if cost > *budget {
                    return Err(Box::new(error(
                        400,
                        ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                        &format!(
                            "a multi get request may spend at most \
                             {MAX_SOURCE_NARROWING_WORK} source comparisons, and this one \
                             asks for more"
                        ),
                    )));
                }
                *budget -= cost;
                let visible = state::fgac_permissions::visible_source(rules, source);
                members.insert(SOURCE.to_string(), visible);
            }
        }
    }
    Ok(view)
}

/// Read the addresses the body names.
///
/// A body carrying BOTH forms reads every address of both, in the order the body's members
/// are walked — which is their names' own order, the order the parsed body holds them in,
/// and so the same for two requests carrying the same members however they were written on
/// the wire. An array member this API has no key for is refused rather than dropped, for the
/// reason the search body refuses an unknown member.
fn parse(
    request: &Request<'_>,
    default_index: Option<&str>,
) -> Result<Vec<Address>, Box<RtResponse>> {
    let body = request.json()?.ok_or_else(|| {
        // A body is what names the documents to get, so a request that carries none has not
        // asked for anything: the engine's own parse failure for a required body.
        Box::new(error(400, super::PARSE_EXCEPTION, "request body is required"))
    })?;
    let mut addresses: Vec<Address> = Vec::new();
    // A member whose value is not an array names no form of this API: the engine reads the
    // two forms off the arrays the body carries, so anything else is left alone here and
    // comes to the "no documents to get" refusal below.
    for (member, value) in body.as_object().into_iter().flatten() {
        let Some(named) = value.as_array() else {
            continue;
        };
        match member.as_str() {
            DOCS => parse_documents(named, default_index, &mut addresses)?,
            IDS => parse_ids(named, default_index, &mut addresses),
            other => {
                return Err(Box::new(error(
                    400,
                    super::PARSING_EXCEPTION,
                    &format!("unknown key [{other}] for a START_ARRAY, expected [docs] or [ids]"),
                )))
            }
        }
        if addresses.len() > MAX_MULTI_GET_DOCUMENTS {
            return Err(Box::new(error(
                400,
                ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                &format!(
                    "a multi get request may read at most {MAX_MULTI_GET_DOCUMENTS} documents"
                ),
            )));
        }
    }
    validated(&addresses)?;
    Ok(addresses)
}

/// Read the `docs` form: one object per address, each naming the index and the id it
/// addresses.
fn parse_documents(
    named: &[Value],
    default_index: Option<&str>,
    addresses: &mut Vec<Address>,
) -> Result<(), Box<RtResponse>> {
    for one in named {
        let Some(members) = one.as_object() else {
            return Err(Box::new(error(
                400,
                ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                "Could not parse multi get request. expected a json array of objects.",
            )));
        };
        for member in members.keys() {
            if !ADDRESS_MEMBERS.contains(&member.as_str()) {
                return Err(Box::new(error(
                    400,
                    super::PARSE_EXCEPTION,
                    &format!("failed to parse multi get request. unknown field [{member}]"),
                )));
            }
        }
        addresses.push(Address {
            index_name: members
                .get(INDEX)
                .and_then(Value::as_str)
                .map(str::to_string)
                .or_else(|| default_index.map(str::to_string))
                .unwrap_or_default(),
            id: members
                .get(ID)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            source: source_asked(members.get(SOURCE))?,
        });
    }
    Ok(())
}

/// Read the `ids` form: one id per address, every one of them read from the index the path
/// named — which is why a request in this form that names no index names no index for any
/// of its addresses.
fn parse_ids(named: &[Value], default_index: Option<&str>, addresses: &mut Vec<Address>) {
    for one in named {
        addresses.push(Address {
            index_name: default_index.unwrap_or_default().to_string(),
            // A value that is not text is no id: it names no document, which the validation
            // below states as the id this address is missing.
            id: one.as_str().unwrap_or_default().to_string(),
            source: SourceAsked::Whole,
        });
    }
}

/// What an address's `_source` member asks of the source its entry reports.
///
/// The member travels in every form the engine accepts: a boolean for the whole source or
/// none of it, one pattern, an array of patterns, and an object naming the patterns to
/// include and to exclude — each of them rendered as the field-pattern rules
/// [`state::fgac_permissions::visible_source`] takes. A value in no form at all asks nothing
/// of the source, so the whole of it is reported.
///
/// An address asking for more patterns than [`MAX_SOURCE_PATTERNS`], or one pattern longer
/// than [`MAX_SOURCE_PATTERN_CHARACTERS`], is REFUSED here rather than narrowed: both are
/// factors of what matching the document costs, and the bound is stated before any of it is
/// matched.
fn source_asked(member: Option<&Value>) -> Result<SourceAsked, Box<RtResponse>> {
    let rules = match member {
        None | Some(Value::Bool(true)) => return Ok(SourceAsked::Whole),
        Some(Value::Bool(false)) => return Ok(SourceAsked::None),
        Some(Value::String(pattern)) => patterns(pattern, ""),
        Some(Value::Array(named)) => named
            .iter()
            .filter_map(Value::as_str)
            .flat_map(|pattern| patterns(pattern, ""))
            .collect(),
        Some(Value::Object(members)) => {
            let mut rules: Vec<String> = Vec::new();
            for spelling in SOURCE_INCLUDES {
                rules.extend(listed(members.get(spelling), ""));
            }
            for spelling in SOURCE_EXCLUDES {
                rules.extend(listed(members.get(spelling), EXCLUDED));
            }
            rules
        }
        Some(_) => return Ok(SourceAsked::Whole),
    };
    if rules.len() > MAX_SOURCE_PATTERNS {
        return Err(Box::new(error(
            400,
            ingest::ILLEGAL_ARGUMENT_EXCEPTION,
            &format!(
                "a multi get address may narrow its source with at most \
                 {MAX_SOURCE_PATTERNS} field patterns, and this one names {}",
                rules.len()
            ),
        )));
    }
    if let Some(longest) = rules
        .iter()
        .map(|rule| rule.chars().count())
        .find(|characters| *characters > MAX_SOURCE_PATTERN_CHARACTERS)
    {
        return Err(Box::new(error(
            400,
            ingest::ILLEGAL_ARGUMENT_EXCEPTION,
            &format!(
                "a multi get source field pattern may be at most \
                 {MAX_SOURCE_PATTERN_CHARACTERS} characters, and this one is {longest}"
            ),
        )));
    }
    Ok(SourceAsked::Narrowed(rules))
}

/// The field patterns one member of a `_source` object names, each carrying `prefix` — the
/// list form and the single-pattern form a client writes either of.
fn listed(member: Option<&Value>, prefix: &str) -> Vec<String> {
    match member {
        Some(Value::String(pattern)) => patterns(pattern, prefix),
        Some(Value::Array(named)) => named
            .iter()
            .filter_map(Value::as_str)
            .flat_map(|pattern| patterns(pattern, prefix))
            .collect(),
        _ => Vec::new(),
    }
}

/// One pattern value as the rules it states: the engine takes a comma-separated list
/// wherever it takes a pattern, so `a,b` names two fields.
fn patterns(value: &str, prefix: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|pattern| !pattern.is_empty())
        .map(|pattern| format!("{prefix}{pattern}"))
        .collect()
}

/// The engine's own validation of the addresses a body named, run before any of them is
/// read: a request that named none has asked for nothing, and an address missing either
/// half of what it addresses names no document.
///
/// Every failing address is reported, numbered as the engine numbers them — the request is
/// refused for everything wrong with it rather than for the first thing.
fn validated(addresses: &[Address]) -> Result<(), Box<RtResponse>> {
    let mut failures: Vec<String> = Vec::new();
    if addresses.is_empty() {
        failures.push("no documents to get".to_string());
    }
    for (at, address) in addresses.iter().enumerate() {
        if address.index_name.is_empty() {
            failures.push(format!("index is missing for doc {at}"));
        }
        if address.id.is_empty() {
            failures.push(format!("id is missing for doc {at}"));
        }
    }
    if failures.is_empty() {
        return Ok(());
    }
    let mut stated = String::from("Validation Failed: ");
    for (at, failure) in failures.iter().enumerate() {
        stated.push_str(&format!("{}: {failure};", at.saturating_add(1)));
    }
    Err(Box::new(error(
        400,
        ACTION_REQUEST_VALIDATION_EXCEPTION,
        &stated,
    )))
}
