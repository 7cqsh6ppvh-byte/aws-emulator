// SPDX-License-Identifier: CC0-1.0

//! The REINDEX API: `POST /_reindex`, which "copies documents from a source index into a
//! destination index" — the standard way a client moves documents into a corrected mapping
//! without re-ingesting them from its own source of truth.
//!
//! The documents it copies are the ones the SOURCE's own query selects, resolved through the
//! data plane's own search ([`super::selected_documents`]): the same query vocabulary and
//! the same index resolution a `_search` over that source uses, so a reindex copies exactly
//! the documents such a search reports. Each of them is then WRITTEN into the destination
//! through the one write path every document of this service goes through
//! ([`state::ingest::index_into`]) — so the destination's own mapping governs the copy, a
//! document its mappings refuse is reported as that copy's failure rather than being
//! written, and a destination the cluster does not hold yet is created exactly as a write to
//! a missing index creates one.
//!
//! The figures it answers are what it really did — the documents selected, the ones written
//! where the destination held no such id and the ones written over a document it did hold —
//! through the one report every by-query write is rendered from
//! ([`state::by_query_tasks::ByQueryReport`]).

use aws_smithy_runtime_api::http::Response as RtResponse;
use serde_json::{json, Value};

use crate::state::{
    self, by_query_tasks::ByQueryReport, fgac, ingest, Copied, Domain, SubmittedByQuery,
    TASK_QUOTA,
};

use super::{
    delete_by_query, error, guarded, index_not_found, ok, wrong_method, Answering,
    CrossCluster, Request, MAX_RESULT_WINDOW,
};

/// The member the request names what to copy FROM in, and the member it names what to copy
/// INTO.
const SOURCE: &str = "source";

/// See [`SOURCE`].
const DEST: &str = "dest";

/// The member either section names its index in.
const INDEX_MEMBER: &str = "index";

/// The member the source section carries the query that selects the documents in, and the
/// member it carries the ORDER they are selected in — the two sections of a search a reindex
/// source states.
const QUERY_MEMBER: &str = "query";

/// See [`QUERY_MEMBER`].
const SORT_MEMBER: &str = "sort";

/// The member the source names the size of one batch of its scroll in, beside the parameter
/// every by-query write takes it as.
const SIZE_MEMBER: &str = "size";

/// The member the DESTINATION says what to do about a document it already holds with, and
/// the two values it takes: `create` writes only ids the destination holds none of, and
/// `index` overwrites.
const OP_TYPE: &str = "op_type";

/// See [`OP_TYPE`].
const OP_TYPE_CREATE: &str = "create";

/// See [`OP_TYPE`].
const OP_TYPE_INDEX: &str = "index";

/// The two members every by-query write says what to do about a write that CONFLICTS with,
/// and the two values they take: `proceed` counts the conflict and goes on, `abort` stops the
/// write. Shared with the update by query, which carries the same member
/// ([`super::update_by_query`]).
pub(super) const CONFLICTS: &str = "conflicts";

/// See [`CONFLICTS`].
pub(super) const CONFLICTS_PROCEED: &str = "proceed";

/// See [`CONFLICTS`].
pub(super) const CONFLICTS_ABORT: &str = "abort";

/// `POST /_reindex`.
pub(super) fn reindex_request(
    domain: &mut Domain,
    request: &Request<'_>,
    files: &state::analysis::PackageFiles,
) -> RtResponse {
    match request.method {
        "POST" => guarded(domain, request, fgac::ACTION_REINDEX, |domain| {
            reindex(domain, request, files)
        }),
        _ => wrong_method(request, "POST"),
    }
}

/// Copy the documents the source selects into the destination, and answer what the copy came
/// to — or, for a request that does not wait for it, the handle of the run that performed it.
fn reindex(
    domain: &mut Domain,
    request: &Request<'_>,
    files: &state::analysis::PackageFiles,
) -> RtResponse {
    let body = match request.json() {
        Ok(body) => body.unwrap_or(Value::Null),
        Err(refusal) => return *refusal,
    };
    let Some(source) = named_index(&body, SOURCE) else {
        return missing(&format!("{SOURCE}.{INDEX_MEMBER}"));
    };
    let Some(dest) = named_index(&body, DEST) else {
        return missing(&format!("{DEST}.{INDEX_MEMBER}"));
    };
    // The source has to be there: a copy from an index the cluster does not hold selects
    // nothing, and the engine states the missing index rather than reporting a copy of no
    // documents.
    if domain.resolved_indexes(&source).is_empty() {
        return index_not_found(&source);
    }
    // The destination takes the writes this copy makes, so an index that is CLOSED refuses
    // them — the block closing it put there, read where every write of this service reads it
    // ([`state::index_blocks`]).
    for name in domain.resolved_indexes(&dest) {
        if let Some(refusal) =
            super::block_refusal(domain, &name, state::index_blocks::Level::Write)
        {
            return refusal.response();
        }
    }
    let limit = match delete_by_query::requested_limit(&body, request) {
        Ok(limit) => limit,
        Err(refusal) => return *refusal,
    };
    let scroll_size = match requested_batch(&body, request) {
        Ok(scroll_size) => scroll_size,
        Err(refusal) => return *refusal,
    };
    let throttle = match delete_by_query::requested_throttle(request) {
        Ok(throttle) => throttle,
        Err(refusal) => return *refusal,
    };
    // "wait_for_completion: … defaults to true", and the asynchronous form is the one that
    // turns it off — read by the same reading every by-query write reads it with.
    let waits = match delete_by_query::waits_for_completion(request) {
        Ok(waits) => waits,
        Err(refusal) => return *refusal,
    };
    if !waits && domain.by_query_tasks_running() >= TASK_QUOTA {
        return error(
            400,
            ingest::ILLEGAL_ARGUMENT_EXCEPTION,
            &format!(
                "cluster [{}] is already running the maximum of {TASK_QUOTA} by-query \
                 tasks, so the copy could not be started",
                super::cluster_name(domain)
            ),
        );
    }
    // "op_type: set to `create` to only index documents that do not already exist", and
    // "conflicts: set to `proceed` to continue reindexing even if there are conflicts" — the
    // two members that decide what the copy does about a document the destination already
    // holds. A value that is neither of the two words the engine takes is refused rather
    // than read as the other one.
    let creates_only = match named_word(&body, &[DEST, OP_TYPE], &[OP_TYPE_CREATE, OP_TYPE_INDEX])
    {
        Ok(named) => named == Some(OP_TYPE_CREATE),
        Err(refusal) => return *refusal,
    };
    let proceeds = match named_word(&body, &[CONFLICTS], &[CONFLICTS_PROCEED, CONFLICTS_ABORT]) {
        Ok(named) => named == Some(CONFLICTS_PROCEED),
        Err(refusal) => return *refusal,
    };
    let selected = match selected(domain, request, &source, &body, files, limit) {
        Ok(selected) => selected,
        Err(refusal) => return *refusal,
    };
    // How many documents the SELECTION named, which is what the report's `total` is of: the
    // documents the copy reached, whatever each of them then came to.
    let matched = selected.len();
    let copy = copied(domain, request, &dest, selected, creates_only, proceeds);
    // The documents were selected by a QUERY over the source, so each of them was READ: the
    // domain's search slow log has a record of that read where the index's own threshold
    // makes it slow, exactly as it has one for a `_search` over the same documents.
    super::record_searched(domain, request, &source);
    let report = ByQueryReport {
        took: request.took(),
        // The copy reached every document the selection named: what stopped it is the end of
        // that subset, the `max_docs` the request capped it with, or a conflict it was told
        // to abort on, and none of those leaves a selected document unreached.
        timed_out: false,
        // "total: the number of documents that were successfully processed" is the figure the
        // SELECTION came to — what each of those documents then came to is the created,
        // updated, conflict and failure counts beside it, so a document the destination
        // refused is counted here and reported there.
        total: matched,
        deleted: 0,
        created: copy.written.created,
        updated: copy.written.updated,
        conflicts: copy.conflicts,
        // A copy writes every document it reached: it leaves none untouched.
        noops: 0,
        processed: matched,
        scroll_size,
        requests_per_second: throttle,
        // Nothing padded the work: this plane never holds a caller's connection open for a
        // span.
        throttled: ::std::time::Duration::ZERO,
    };
    if waits {
        let mut rendered = report.rendered_copy();
        if let (Some(members), false) = (rendered.as_object_mut(), copy.failures.is_empty()) {
            members.insert("failures".to_string(), Value::Array(copy.failures));
        }
        return ok(&rendered);
    }
    // The request did not wait, so what it is answered with is the HANDLE of the run — a run
    // this call has already performed, which is what a poll of the handle reports
    // ([`state::by_query_tasks::ByQueryTask::finished`]).
    let node = state::logging_node_id(domain);
    let number = domain.take_by_query_task_number();
    let task = state::ByQueryTask::finished(
        SubmittedByQuery {
            node,
            number,
            action: fgac::ACTION_REINDEX,
            description: format!("reindex from [{source}] to [{dest}]"),
            scroll_size,
            requests_per_second: throttle,
        },
        Copied {
            // The documents the selection named, as the report's own `total` counts them.
            total: matched,
            ..copy.written
        },
        request.at,
    );
    let handle = domain.register_by_query_task(task);
    ok(&json!({ delete_by_query::TASK_MEMBER: handle }))
}

/// What the copy did: the counts it came to, the documents it would not overwrite, and the
/// per-document failures the destination refused.
struct Copy {
    written: Copied,
    conflicts: usize,
    failures: Vec<Value>,
}

/// The documents one batch of the copy's scroll carries: the SOURCE's own `size`, which is
/// where a reindex names it, and otherwise the parameter every by-query write takes it as.
fn requested_batch(body: &Value, request: &Request<'_>) -> Result<usize, Box<RtResponse>> {
    match body.get(SOURCE).and_then(|section| section.get(SIZE_MEMBER)) {
        Some(named) => {
            let counted = match named {
                Value::Number(number) => number.as_u64().filter(|size| *size > 0),
                _ => None,
            };
            counted.map(|size| usize::try_from(size).unwrap_or(usize::MAX)).ok_or_else(|| {
                Box::new(error(
                    400,
                    ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                    &format!(
                        "Failed to parse int parameter [{SIZE_MEMBER}] with value [{named}]"
                    ),
                ))
            })
        }
        None => delete_by_query::requested_scroll_size(request),
    }
}

/// The word the member at `path` names, out of the `takes` the engine registers for it — or
/// the engine's refusal of a value that is none of them, since reading such a value as one
/// of the words would do what the client did not ask for. `None` where the request names
/// the member not at all.
///
/// `pub(super)` because every by-query write reads the words its members take this way — the
/// `conflicts` an update by query carries among them ([`super::update_by_query`]) — so one
/// member has one reading and one refusal.
pub(super) fn named_word(
    body: &Value,
    path: &[&str],
    takes: &[&'static str],
) -> Result<Option<&'static str>, Box<RtResponse>> {
    let mut held = body;
    for member in path {
        match held.get(member) {
            Some(next) => held = next,
            None => return Ok(None),
        }
    }
    let written = super::scalar_text(held);
    match takes.iter().find(|takes| **takes == written) {
        Some(named) => Ok(Some(named)),
        None => Err(Box::new(error(
            400,
            ingest::ILLEGAL_ARGUMENT_EXCEPTION,
            &format!(
                "[{}] must be one of [{}], and this request names [{written}]",
                path.join("."),
                takes.join(", ")
            ),
        ))),
    }
}

/// The documents the source selects, as the id and source of each — in the order the
/// source's own `sort` puts them in, which is what decides WHICH of them a `max_docs` keeps.
fn selected(
    domain: &Domain,
    request: &Request<'_>,
    source: &str,
    body: &Value,
    files: &state::analysis::PackageFiles,
    limit: usize,
) -> Result<Vec<(String, Value)>, Box<RtResponse>> {
    let highlighting = super::search::Highlighting::default();
    // The sections the SOURCE states are the sections of a search: the query that selects the
    // documents and the order they are selected in. The selection goes through this surface's
    // own search, which reads them off the request body, so the body it is handed is the
    // source section rendered as a search.
    let section = body.get(SOURCE);
    let mut searched = ::serde_json::Map::new();
    searched.insert(
        QUERY_MEMBER.to_string(),
        section
            .and_then(|section| section.get(QUERY_MEMBER))
            .cloned()
            .unwrap_or_else(|| json!({ "match_all": {} })),
    );
    if let Some(order) = section.and_then(|section| section.get(SORT_MEMBER)) {
        searched.insert(SORT_MEMBER.to_string(), order.clone());
    }
    let searched = Value::Object(searched);
    let rendered = ::serde_json::to_vec(&searched).unwrap_or_default();
    let slice = request.slice(
        vec![source.to_string(), "_search".to_string()],
        "",
        &rendered,
    );
    let sorting = super::search::Sorting::of(&searched, &slice)?;
    let selecting = Answering {
        from: 0,
        // One batch is the engine's own result window, which is also the most documents one
        // index of this emulator holds.
        size: MAX_RESULT_WINDOW,
        sorting: &sorting,
        highlighting: &highlighting,
        // A copy writes the documents the query selected; which of them is the most relevant
        // decides nothing about that, so none of them is ranked.
        scored: false,
        explain: false,
        // It is taken against the indexes as they stand and pages by nothing.
        reader: None,
        after: None,
    };
    let selected = super::selected_documents(
        domain,
        &slice,
        source,
        &CrossCluster::default(),
        files,
        &selecting,
    );
    request.absorb(slice);
    Ok(selected?
        .1
        .into_iter()
        .take(limit)
        .map(|selection| (selection.hit.1, selection.hit.2))
        .collect())
}

/// Write every selected document into `dest`, through the ONE write path every document of
/// this service goes through — so the destination's mappings judge the copy, and a document
/// they refuse is this copy's own failure rather than a refusal of the whole request.
///
/// `creates_only` is the destination's own `op_type`: with it, a document whose id the
/// destination already holds is a VERSION CONFLICT rather than an overwrite — counted and
/// not written. `proceeds` is the request's `conflicts`: "proceed" counts the conflict and
/// goes on, and the default aborts the copy at the first one, which is what makes a reindex
/// into an index that already holds a document a refusal a client can act on.
fn copied(
    domain: &mut Domain,
    request: &Request<'_>,
    dest: &str,
    selected: Vec<(String, Value)>,
    creates_only: bool,
    proceeds: bool,
) -> Copy {
    let domain_arn = domain.arn.clone();
    let mut written = Copied {
        total: 0,
        created: 0,
        updated: 0,
        // A copy removes no document: what it does to one the destination already holds is
        // decided by its own `op_type`.
        deleted: 0,
    };
    let mut conflicts = 0_usize;
    let mut failures: Vec<Value> = Vec::new();
    for (id, source) in selected {
        let rendered = ::serde_json::to_vec(&source).unwrap_or_default();
        // The index the write LANDS in, which a destination addressed by an alias resolves
        // through the one resolution every write of this surface resolves it with.
        let landing = domain.write_index(dest).unwrap_or_else(|_| dest.to_string());
        // Whether the destination already holds this id decides which of the two counts the
        // write adds to, read BEFORE the write since the write is what changes it.
        let held = domain
            .indexes
            .get(&landing)
            .is_some_and(|index| index.documents.contains_key(&id));
        // A CREATE-ONLY copy may not replace the document the destination holds: the
        // condition and its wording are the one statement every create-only write of this
        // surface is held to ([`super::write_conflict`]).
        if creates_only {
            if let Some(refusal) = super::write_conflict(
                domain,
                &landing,
                Some(&id),
                super::Creates::Only,
                None,
            ) {
                conflicts = conflicts.saturating_add(1);
                failures.push(failed(dest, &id, &refusal));
                if proceeds {
                    continue;
                }
                break;
            }
        }
        let write = ingest::DocumentWrite {
            domain: &domain_arn,
            index_name: dest,
            document_id: Some(&id),
            document: &rendered,
            principal_arn: request.principal,
            now: request.at,
        };
        match ingest::index_into(domain, &write) {
            Ok(_) => {
                written.total = written.total.saturating_add(1);
                if held {
                    written.updated = written.updated.saturating_add(1);
                } else {
                    written.created = written.created.saturating_add(1);
                }
            }
            Err(refusal) => failures.push(failed(
                dest,
                &id,
                // The destination is the index the refusal is about, so a copy refused for a
                // missing index names it the way every other index-not-found does.
                &super::Refusal::of_write(&refusal).naming_index(dest),
            )),
        }
    }
    Copy {
        written,
        conflicts,
        failures,
    }
}

/// One document the copy did not write, as its `failures` reports it: the index and id it
/// was written to, and the refusal itself under the cause the engine states it as.
fn failed(dest: &str, id: &str, refused: &super::Refusal) -> Value {
    json!({
        "index": dest,
        "id": id,
        "cause": refused.item_error(),
        "status": refused.status(),
    })
}

/// The index a `source` or `dest` section names, and `None` for a request that names none.
fn named_index(body: &Value, section: &str) -> Option<String> {
    let named = body.get(section)?.get(INDEX_MEMBER)?;
    let named = match named {
        Value::String(one) => one.clone(),
        Value::Array(listed) => listed
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<&str>>()
            .join(","),
        _ => return None,
    };
    (!named.is_empty()).then_some(named)
}

/// The engine's refusal of a request that names neither end of the copy.
fn missing(member: &str) -> RtResponse {
    error(
        400,
        ingest::ILLEGAL_ARGUMENT_EXCEPTION,
        &format!("[{member}] required property is missing"),
    )
}
