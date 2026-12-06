// SPDX-License-Identifier: CC0-1.0

//! The SCAN a `_search` and a `_count` are answered from: how many documents the request
//! selected, the page of hits it asked for, and what each of those hits is answered with.
//!
//! One pass over the documents of the indexes the path names, which is where every section of
//! a search body meets the documents: the query selects them ([`Scan::consider`]), the order
//! ranks the page ([`Scan::trimmed`]), the aggregations observe every selected document, the
//! highlight builds each hit's fragments and the script fields compute each hit's values. What
//! ONE index's documents are read against is resolved once per index ([`Reading`], [`Terms`]),
//! because every document of that index is asked the same questions through the same chains.
//!
//! The bounds one request's work is held to live here with the work they bound: the documents
//! visited, the text analyzed, the clauses evaluated, the page materialised and the result
//! window each index allows.

use super::*;

/// The hits a `_search` answers, over the documents the selected indexes hold — this
/// domain's own, and those of a remote cluster the request named ([`CrossCluster`]).
///
/// Takes the domain MUTABLY because a search that asks to be paged OPENS a scroll context on
/// the cluster for the rest of its result set ([`scroll`]) — the one thing a search writes,
/// and only where the request asked for it.
pub(super) fn search(
    domain: &mut Domain,
    request: &Request<'_>,
    index_name: &str,
    across: &CrossCluster,
    files: &state::analysis::PackageFiles,
    now: SystemTime,
) -> RtResponse {
    // A search taken against a POINT-IN-TIME reader holds that reader open for the keep-alive
    // it asked for, which is what lets a walk outlive the span its open named.
    point_in_time::touched(domain, request, now);
    let answered = match searched(domain, request, index_name, across, files) {
        Ok(answered) => answered,
        Err(refusal) => return *refusal,
    };
    let mut answer = answered.answer;
    // A search that asked to be PAGED opened a context for the rest of the walk, and reports
    // the id a client asks the next page with ([`scroll`]).
    if let Some(walk) = answered.walk {
        match scroll::opened(domain, walk.remaining, walk.page, now, walk.keep_alive) {
            Ok(scroll_id) => {
                answer.insert(scroll::SCROLL_ID_MEMBER.to_string(), json!(scroll_id));
            }
            Err(refusal) => return *refusal,
        }
    }
    ok(&Value::Object(answer))
}

/// The same search for a caller that holds the domain by a SHARED reference and whose
/// request can ask for no scroll: the monitor run, whose query is the monitor's own
/// ([`monitor_run`]).
pub(super) fn search_answer(
    domain: &Domain,
    request: &Request<'_>,
    index_name: &str,
    across: &CrossCluster,
    files: &state::analysis::PackageFiles,
) -> RtResponse {
    match searched(domain, request, index_name, across, files) {
        Ok(answered) => ok(&Value::Object(answered.answer)),
        Err(refusal) => *refusal,
    }
}

/// What a search came to: the answer it is rendered from, and the walk it left for a scroll
/// context to be opened for.
pub(super) struct Answered {
    /// The members the answer carries, apart from the `_scroll_id` only an opened context
    /// has.
    answer: Map<String, Value>,
    /// The documents the search selected and did NOT answer, for a request that asked to be
    /// paged; `None` for every request that did not.
    walk: Option<Walk>,
}

/// The rest of a paged search's result set, as the context opened for it takes it.
struct Walk {
    remaining: Vec<state::scrolls::ScrolledDocument>,
    page: scroll::Page,
    keep_alive: ::std::time::Duration,
}

/// The answer a `_search` comes to over the documents the selected indexes hold.
fn searched(
    domain: &Domain,
    request: &Request<'_>,
    index_name: &str,
    across: &CrossCluster,
    files: &state::analysis::PackageFiles,
) -> Result<Answered, Box<RtResponse>> {
    let body = request.json()?.unwrap_or_else(|| json!({}));
    // The body is read before anything is scanned, so a member the engine has no key for is
    // refused rather than dropped from a search that then answers something else.
    if let Some(refusal) = search::unreadable_member(&body) {
        return Err(refusal);
    }
    let from = paged(&body, "from", request, 0)?;
    let size = paged(
        &body,
        "size",
        request,
        i64::try_from(DEFAULT_SEARCH_SIZE).unwrap_or(10),
    )?;
    // A search that asked to be PAGED walks the whole result set rather than one window of
    // it — that is what a scroll is for — so the scan takes every document the query selects,
    // bounded by what one walk may hold ([`state::scrolls::MAX_SCROLL_DOCUMENTS`]), the first
    // `size` of them are this answer's page and the rest are the walk the `_scroll_id` opens.
    let scrolling = scroll::requested(request);
    let (scanned_from, scanned_size) = match scrolling {
        Some(_) => (0, state::scrolls::MAX_SCROLL_DOCUMENTS),
        None => (from, size),
    };
    // The engine's own bound on how much one search may answer with, which is also what
    // bounds the hits this request materialises: past it the search is refused rather than
    // served. The bound is each INDEX's own `index.max_result_window`, and the refusal is a
    // shard's — the engine applies it while a shard executes the query — so it is answered
    // through the search-phase envelope with the argument failure as its cause. A scroll is
    // the documented way PAST that window, so a search asking to be paged is not held to it.
    let (window, shard_index) = result_window(domain, index_name);
    if scrolling.is_none() && from.saturating_add(size) > window {
        return Err(Box::new(all_shards_failed(
            &shard_index,
            ingest::ILLEGAL_ARGUMENT_EXCEPTION,
            &format!(
                "Result window is too large, from + size must be less than or equal to: \
                 [{window}] but was [{}]. See the scroll api for a more efficient way to \
                 request large data sets. This limit can be set by changing the \
                 [index.{MAX_RESULT_WINDOW_SETTING}] index level setting.",
                from.saturating_add(size)
            ),
        )));
    }
    // Both sections that decide HOW the hits are answered are read before anything is
    // scanned, so a request this surface cannot read either of them from is refused rather
    // than answered as if it had named neither.
    let sorting = search::Sorting::of(&body, request)?;
    let highlighting = search::Highlighting::of(&body)?;
    // The values the request asks each hit to be answered with BESIDE its source are read and
    // COMPILED here for the same reason, and because that is where the engine compiles them:
    // a shard parses the search source before it executes the query, so a script this cluster
    // cannot compile refuses the search rather than being dropped from it.
    let scripts = script_fields::ScriptFields::of(&body, domain, index_name)?;
    let asked = Answering {
        from: scanned_from,
        size: scanned_size,
        sorting: &sorting,
        highlighting: &highlighting,
        // A SEARCH ranks the documents it selects, so every one of them is scored; the
        // arithmetic behind each score is reported only where the request asked for it.
        scored: true,
        explain: search::asked_for(&body, request, search::EXPLAIN),
        // The view the search is taken against, where the request names a reader: its
        // documents are the only ones the scan may see ([`point_in_time`]).
        reader: point_in_time::requested(domain, &body)?,
        // The values a client pages by where it pages by the order's own values rather than
        // by an offset into the result set.
        after: body
            .get(SEARCH_AFTER)
            .and_then(Value::as_array)
            .map(|named| named.iter().take(MAX_SEARCH_AFTER_VALUES).cloned().collect()),
    };
    let (total, hits, aggregated) =
        selected_documents(domain, request, index_name, across, files, &asked)?;
    record_searched(domain, request, index_name);
    // The hits a search asking to be paged ANSWERS are the first page of the walk; the rest
    // are what the context it opens carries ([`scroll`]).
    let mut hits = hits;
    let max_score = hits
        .iter()
        .map(|selection| selection.score)
        .fold(None, |most: Option<f64>, score| {
            Some(most.map_or(score, |most| most.max(score)))
        });
    let walk = scrolling.map(|keep_alive| Walk {
        remaining: hits
            .split_off(size.min(hits.len()))
            .iter()
            .map(|selection| state::scrolls::ScrolledDocument {
                index_name: selection.hit.0.clone(),
                id: selection.hit.1.clone(),
                score: selection.score,
            })
            .collect(),
        page: scroll::Page {
            size: size.max(1),
            total,
            max_score,
        },
        keep_alive,
    });
    // The script fields are a FETCH-phase section, so they are computed for the hits this page
    // carries and in their order.
    let computed = scripts.answered(domain, &hits)?;
    // Whether each hit reports the REVISION the searchable view holds for it, which is what a
    // client proves a write touched a document with.
    let versioned = search::asked_for(&body, request, search::VERSION);
    let sorted = !sorting.is_empty();
    let hits: Vec<Value> = hits
        .into_iter()
        .zip(computed)
        .map(|(selection, computed)| {
            let (index, id, source) = selection.hit;
            let mut hit = Map::new();
            hit.insert("_index".to_string(), json!(index));
            hit.insert("_id".to_string(), json!(id));
            // How relevant the query found the document, which is what the page was ranked
            // by where the request named no order of its own ([`scoring`]).
            hit.insert("_score".to_string(), json!(selection.score));
            // The REVISION the searchable view holds for the document, reported where the
            // request asked for versions: a write that is not published yet leaves the hit
            // carrying the version the last refresh did publish.
            if versioned {
                hit.insert("_version".to_string(), json!(selection.version));
            }
            // The `_routing` the document was written with, reported beside its id: it is
            // part of the document's own address, so a client reading a hit can address the
            // document again ([`state::ingest::IndexedDocument::routing`]). A document
            // routed by its id has none to report.
            if let Some(routing) = selection.routing {
                hit.insert("_routing".to_string(), json!(routing));
            }
            hit.insert("_source".to_string(), source);
            // The arithmetic the score came from, for a request that asked `explain`.
            if let Some(explanation) = selection.explanation {
                hit.insert(search::EXPLANATION_MEMBER.to_string(), explanation);
            }
            // The values the order was taken on are answered beside the hit, which is what
            // a client pages with; a request naming no order has none to answer.
            if sorted {
                hit.insert(
                    search::SORT_MEMBER.to_string(),
                    Value::Array(sorting.answered(selection.sort)),
                );
            }
            if let Some(highlight) = selection.highlight {
                hit.insert(search::HIGHLIGHT_MEMBER.to_string(), highlight);
            }
            // What each script field this request declared computed for THIS hit; a request
            // that declared none has nothing to carry.
            if let Some(computed) = computed {
                hit.insert(script_fields::FIELDS_MEMBER.to_string(), computed);
            }
            Value::Object(hit)
        })
        .collect();
    let mut answer = Map::new();
    answer.insert("timed_out".to_string(), json!(false));
    answer.insert(
        "_shards".to_string(),
        read_shards(domain, request, index_name),
    );
    answer.insert(
        "hits".to_string(),
        json!({
            "total": { "value": total, "relation": "eq" },
            // The greatest score among the hits the request is ANSWERED with, which a
            // request that asked for no hit at all — one aggregating over the documents
            // rather than reading them — has none of.
            "max_score": max_score.map_or(Value::Null, |most| json!(most)),
            "hits": hits,
        }),
    );
    // The summaries the request asked OVER those documents, reported beside them; a request
    // that asked for none carries no such section.
    if !aggregated.is_empty() {
        answer.insert("aggregations".to_string(), aggregated.reported());
    }
    Ok(Answered { answer, walk })
}

/// The `_shards` summary a READ of `index_name` answers: how many shards the read was
/// executed on.
///
/// "total" is the shards the request was SENT TO, which is what a client reads to tell a
/// search that fanned out over an index from one pinned to a single shard: every shard of
/// each index the path resolved to, or — for a request naming `routing` — the one shard per
/// index each routing value selects ([`state::Index::routed_shard`]). A CLOSED index is
/// searched by nothing, so none of its shards is counted ([`index_state`]).
///
/// Every shard of this cluster is allocated and answers, so the successful count is the
/// total and nothing is skipped or failed.
pub(super) fn read_shards(domain: &Domain, request: &Request<'_>, index_name: &str) -> Value {
    let routing: Option<Vec<String>> = request.parameter(ROUTING_PARAMETER).map(|named| {
        named
            .split(',')
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect()
    });
    let mut total = 0_i64;
    for name in resolved_indexes(domain, Some(index_name)).unwrap_or_default() {
        let Some(index) = domain.indexes.get(name) else {
            continue;
        };
        if index.closed {
            continue;
        }
        total = total.saturating_add(match &routing {
            Some(values) => {
                let selected: BTreeSet<i64> =
                    values.iter().map(|value| index.routed_shard(value)).collect();
                i64::try_from(selected.len()).unwrap_or(i64::MAX)
            }
            None => setting_number(&index.schema, NUMBER_OF_SHARDS)
                .unwrap_or(1)
                .clamp(1, state::cluster_health::MAX_SHARDS_PER_INDEX),
        });
    }
    json!({ "total": total, "successful": total, "skipped": 0, "failed": 0 })
}

/// Note the read a search or a count performed: ONE record per index the path named for the
/// domain's search slow-log publishing, because the threshold that decides whether the read
/// was slow is each index's own — and ONE search for the domain's own `SearchRate` series,
/// because the request asked the cluster for one search of the documents it named, whatever
/// the scan that answered it visited ([`state::search_rate`]).
///
/// Called by the step that SERVED the read, once it has been served, so neither is noted for a
/// request the cluster refused before it executed anything.
pub(super) fn record_searched(domain: &Domain, request: &Request<'_>, named: &str) {
    request.searches.set(request.searches.get().saturating_add(1));
    let took = request.took();
    let source = ::std::str::from_utf8(request.body).unwrap_or_default();
    let served: Vec<state::log_publishing::Served<'_>> = resolved_indexes(domain, Some(named))
        .unwrap_or_default()
        .into_iter()
        .map(|index| state::log_publishing::Served::Searched {
            index,
            took,
            source,
        })
        .collect();
    request.record_served(domain, &served);
}

/// The PAGE a search asks for under `name` — `from` or `size` — or the engine's refusal of a
/// negative one.
///
/// Either names a count of hits, and no count is negative: the engine refuses such a request
/// rather than reading the value as another number, because a page the caller did not ask for
/// is not the page it asked for. Stated as the illegal argument it is, naming the member and
/// the value the request sent.
pub(super) fn paged(
    body: &Value,
    name: &str,
    request: &Request<'_>,
    default: i64,
) -> Result<usize, Box<RtResponse>> {
    let stated = body
        .get(name)
        .and_then(Value::as_i64)
        .or_else(|| request.parameter(name).and_then(|text| text.parse().ok()))
        .unwrap_or(default);
    usize::try_from(stated).map_err(|_| {
        Box::new(error(
            400,
            ingest::ILLEGAL_ARGUMENT_EXCEPTION,
            &format!("[{name}] parameter cannot be negative, found [{stated}]"),
        ))
    })
}

/// The setting an index carries its own result window in, which is the one the refusal past
/// that window names as the way to change it — under the `index` section every index setting
/// is addressed in.
pub(super) const MAX_RESULT_WINDOW_SETTING: &str = "max_result_window";

/// The window a search over the indexes `named` names is bounded by, and the index whose
/// shard the refusal past it comes from.
///
/// `index.max_result_window` is each INDEX's own setting, and the engine applies it per shard,
/// so a request over several indexes is bounded by the SMALLEST window among them — the first
/// shard to refuse is the one whose index holds that window. An index that states none has the
/// setting's own default ([`MAX_RESULT_WINDOW`]), which is also what bounds a request that
/// resolves to no index of this domain at all.
pub(super) fn result_window(domain: &Domain, named: &str) -> (usize, String) {
    let mut window = MAX_RESULT_WINDOW;
    let mut index_name = named.to_string();
    for index in resolved_indexes(domain, Some(named))
        .unwrap_or_default()
        .into_iter()
        .filter_map(|name| domain.indexes.get(name))
    {
        let stated = setting_number(&index.schema, MAX_RESULT_WINDOW_SETTING)
            .and_then(|stated| usize::try_from(stated).ok())
            .unwrap_or(MAX_RESULT_WINDOW);
        if stated <= window {
            window = stated;
            index_name = index.index_name.clone();
        }
    }
    (window, index_name)
}

/// How a search asks for its answer beside the query that selects the documents: the page it
/// wants, the order it wants that page taken in, and the fragments it wants on each hit.
///
/// A `_count` asks for none of them — it reports how many documents the query selected and
/// materialises no hit at all — so it is the empty one of these.
pub(super) struct Answering<'a> {
    pub(super) from: usize,
    pub(super) size: usize,
    pub(super) sorting: &'a search::Sorting,
    pub(super) highlighting: &'a search::Highlighting,
    /// Whether the documents the query selects are RANKED: a search ranks them, so each is
    /// scored and the page is the most relevant of them, while a count reports how many there
    /// are and ranks nothing ([`scoring`]).
    pub(super) scored: bool,
    /// Whether each hit carries the arithmetic its score came from, which is what `explain`
    /// asks for.
    pub(super) explain: bool,
    /// The POINT-IN-TIME reader the search is taken against, where it names one: the
    /// documents it froze are the only ones the scan may see, which is what isolates a walk
    /// over it from everything written since ([`state::point_in_time`]).
    pub(super) reader: Option<&'a state::point_in_time::PointInTime>,
    /// The sort values the page starts AFTER, where the request named them: `search_after`
    /// pages a result set by the order's own values rather than by an offset into it, so a
    /// document at or before them is on no page of this request.
    pub(super) after: Option<Vec<Value>>,
}

/// How many documents the request selects, and the ones on the page it asked for — every
/// document of the indexes its path names that the query it carries matches, in the order
/// the request's `sort` puts them in, or in index then id order where it names none.
///
/// The documents are the ones a SEARCH sees: the view each index's last refresh published
/// ([`state::index_refresh`]), so a write an index is still holding is in no total and on no
/// page — the near-real-time contract a search is answered under, where a read of that
/// document by its id is realtime.
///
/// Three bounds, so one request's work is bounded whatever its path says: the number of
/// comma-separated patterns it may name ([`MAX_NAMED_INDEX_PATTERNS`]); the resolved index
/// set is DE-DUPLICATED, so repeating a pattern cannot multiply the scan or double-count a
/// document; and the documents visited are capped at the whole store once
/// ([`MAX_DOCUMENTS_VISITED`]) — over the whole CLIENT REQUEST and not per pass, so a
/// request that fans out into several searches is held to the one budget ([`Work`]). Only
/// the page is MATERIALISED — with a `sort`, the
/// candidates for it, which [`Scan`] keeps bounded by `from + size` — so what one request
/// allocates is bounded by the page it asked for and not by the documents the domain holds.
pub(super) fn selected_documents(
    domain: &Domain,
    request: &Request<'_>,
    index_name: &str,
    across: &CrossCluster,
    files: &state::analysis::PackageFiles,
    asked: &Answering<'_>,
) -> Result<Selected, Box<RtResponse>> {
    // The work the whole client request has already spent on its earlier passes, which is
    // what makes the budgets below one request's rather than one pass's: a request past
    // either of them is refused instead of starting another scan.
    if request.work.visited.get() > MAX_DOCUMENTS_VISITED {
        return Err(Box::new(error(
            400,
            ingest::ILLEGAL_ARGUMENT_EXCEPTION,
            &format!("a request may visit at most {MAX_DOCUMENTS_VISITED} documents"),
        )));
    }
    if request.work.analyzed.get() > MAX_ANALYZED_BYTES {
        return Err(Box::new(error(
            400,
            ingest::ILLEGAL_ARGUMENT_EXCEPTION,
            &format!("a request may analyze at most {MAX_ANALYZED_BYTES} bytes of text"),
        )));
    }
    let Answering {
        from,
        size,
        sorting,
        ..
    } = *asked;
    let body = request.json()?.unwrap_or_else(|| json!({}));
    // The body AS SENT, which a refusal of the query names the position in.
    let source = ::std::str::from_utf8(request.body).ok();
    // The query a request states in its BODY, or — where it states none there — the one its
    // QUERY STRING states, which is the URI form of a search ([`query_string`]).
    let select = match body.get("query") {
        Some(query) => selector(Some(query), 0, source)?,
        None => match query_string::requested(request)? {
            Some(select) => select,
            None => selector(None, 0, source)?,
        },
    };
    let patterns = named_patterns(index_name)?;
    // A `BTreeSet` of names, so an index named twice is scanned once and the order is the
    // store's own: two reads of one domain report the same documents in the same order.
    let mut named: BTreeSet<&str> = BTreeSet::new();
    // The remote patterns, de-duplicated the same way, and resolved against what the
    // remote clusters answered rather than against this domain's own indexes.
    let mut remote = BTreeSet::new();
    for pattern in patterns {
        if pattern.contains(REMOTE_CLUSTER_SEPARATOR) {
            // A `<cluster>:<index>` pattern names a TARGET of another cluster, and a target
            // this domain cannot resolve — an alias no connection of it carries, or an index
            // the cluster that alias names does not hold — is a target that is not there,
            // which is the missing index the pattern names.
            if !across.resolved.contains_key(pattern) {
                return Err(Box::new(index_not_found(pattern)));
            }
            remote.insert(pattern);
            continue;
        }
        // The indexes this pattern names, with the CLOSED ones decided about: one the
        // pattern names explicitly refuses the read before anything is scanned, and a
        // pattern that expands leaves closed indexes out of what it resolved — so a
        // cluster-wide read still answers while one of its indexes is closed
        // ([`index_state`]).
        let resolved = matched_indexes(domain, pattern)?;
        if let Some(refusal) = index_state::closed_refusal(domain, pattern, &resolved) {
            return Err(Box::new(refusal));
        }
        named.extend(index_state::searchable(domain, pattern, resolved));
    }
    // A clause naming a field PATTERN — a `multi_match` over one, a query-string clause that
    // names no field — asks its question of the fields the NAMED INDEXES map, because which
    // fields such a pattern names is a property of those mappings and not of the query. The
    // expansion is charged against the engine's own clause ceiling AS IT RUNS
    // ([`Selector::expanded`]) and the tree it produces is counted against that ceiling again
    // below, so neither a pattern nor the mappings it meets can multiply what one request
    // evaluates per document.
    let mut breadth = MAX_QUERY_CLAUSES;
    let select = select.expanded(&mapped_fields(domain, &named), &mut breadth)?;
    // A query's BREADTH is bounded as its depth is: past the engine's own clause ceiling
    // the query is refused rather than evaluated clause by clause against every document,
    // so the work one request causes is bounded by this constant and not by the size of its
    // body. EVERY clause counts, analyzed or not, selective or not: each is re-evaluated per
    // document ([`Selector::clauses`]), and the reading itself is bounded by the same
    // ceiling ([`selector`]).
    if select.clauses() > MAX_QUERY_CLAUSES {
        return Err(too_many_clauses());
    }
    // The clauses a `match` asks an ANALYZED question with — the field each names and the
    // text it asks about — so each index resolves its chains and analyzes each query text
    // ONCE, before its documents are scanned, rather than per document.
    let mut analyzed = BTreeSet::new();
    select.analyzed_clauses(&mut analyzed);
    let mut scan = Scan {
        from,
        size,
        visited: 0,
        total: 0,
        page: Vec::new(),
        sorting,
        // Where the request names no order of its own the page is the most RELEVANT
        // documents, which is the order a search answers its hits in; a count ranks
        // nothing, because it answers no hit.
        relevance: asked.scored && sorting.is_empty(),
        // The values the page starts after, where the request named them.
        after: asked.after.clone(),
        // The summaries the request asked for, read before anything is scanned for the
        // reason the two sections above are: a section this surface cannot read is refused
        // rather than answered as if the request had named none.
        aggregating: aggregations::Aggregations::of(&body)?,
    };
    // The analysis budget the WHOLE scan shares, held here rather than on the per-index
    // chains so the indexes a request names cannot each spend it over again.
    let budget = ::std::cell::Cell::new(0_usize);
    // The `routing` values the request names, each of which selects ONE shard of every index
    // the scan reads ([`super::ROUTING_PARAMETER`]).
    let routing: Option<Vec<String>> = request.parameter(ROUTING_PARAMETER).map(|named| {
        named
            .split(',')
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect()
    });
    // This domain's own documents first, then every remote cluster's, each in index then
    // id order — so one query over a local and a remote index reports a stable sequence.
    // Each index's documents are judged by THAT index's own analysis chain, which is what
    // its own settings and mappings compose.
    for name in &named {
        let Some(index) = domain.indexes.get(*name) else {
            continue;
        };
        // An index a client has READ-blocked is read by no search: the block refuses the
        // request rather than leaving its documents out of the answer
        // ([`state::index_blocks`]).
        if let Some(block) =
            state::index_blocks::in_force(index, state::index_blocks::Level::Read)
        {
            return Err(Box::new(
                super::Refusal::of_blocked(&index.index_name, block).response(),
            ));
        }
        let analysis = state::analysis::IndexAnalysis::of(&index.schema);
        // An order can only be taken on values the index holds per document, so a key
        // naming a field it holds none for is refused — per shard, as the engine refuses
        // it, since it is that index's own mappings that decide it.
        if let Some(field) = sorting.without_doc_values(&analysis) {
            return Err(Box::new(all_shards_failed(
                &index.index_name,
                ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                &fielddata_disabled(field),
            )));
        }
        // Every aggregation is taken on those same per-document values, so one naming a
        // field the index holds none for is refused the same way rather than answered with
        // no buckets — an empty bucket list says the selected documents hold no such value,
        // which is not what a field that could not be read at all means.
        if let Some(field) = scan.aggregating.without_doc_values(&analysis) {
            return Err(Box::new(all_shards_failed(
                &index.index_name,
                ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                &fielddata_disabled(field),
            )));
        }
        // A bound the field it is compared against reads no value of its type from states no
        // limit at all, so the request is refused rather than answered from a comparison
        // nothing could take — per shard, for the same reason the order above is.
        if let Some(bound) = select.unreadable_bound(&analysis) {
            return Err(Box::new(all_shards_failed(
                &index.index_name,
                PARSE_EXCEPTION,
                &unreadable_date(&bound),
            )));
        }
        // A `nested` clause asks its question of the sub-documents of one `nested` field, so a
        // path this index maps as no such field is a question it cannot be asked: refused per
        // shard, exactly as the bound above is, rather than answered with no hits.
        if let Some(path) = select
            .unmapped_nested_path(&analysis)
            .or_else(|| scan.aggregating.unmapped_nested_path(&analysis))
        {
            return Err(Box::new(all_shards_failed(
                &index.index_name,
                ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                &format!("[nested] failed to find nested object under path [{path}]"),
            )));
        }
        // What the caller may SEE of THIS index, which is its own roles' narrowing of it:
        // the documents the document-level security admits are the only ones the scan
        // considers, and the fields the field-level security hides are not in the document
        // the scan is handed at all — so such a field matches no clause of the query and
        // appears in no hit, which is the one effect hiding a field has.
        let visibility = visible_to(domain, request, &index.index_name);
        let reading = Reading::of(
            analysis,
            files,
            &analyzed,
            &select,
            asked,
            &budget,
            dls_selector(&visibility),
        )?;
        // The corpus numbers the relevance of THIS index's documents is computed from, read
        // over the documents a search of it sees ([`scoring`]) — so a document's score is a
        // function of the index it is in, as the engine's own similarity is. A query whose
        // clauses all weigh every document alike reads no corpus at all.
        let scoring = asked.scored.then(|| {
            scoring::Scoring::of(&select, &reading.terms, index.searchable(), asked.explain)
        }).flatten();
        // WHICH SHARDS of this index the search is sent to: the ones the `routing` values the
        // request names hash to, and every shard where it names none. A document on another
        // shard is reached by nothing the search asked, so it is in no total and on no page
        // ([`state::Index::routed_shard`]).
        let routed: Option<Vec<i64>> = routing.as_ref().map(|values| {
            values
                .iter()
                .map(|value| index.routed_shard(value))
                .collect()
        });
        for searchable in index.searchable() {
            if routed.as_ref().is_some_and(|routed| {
                !routed.contains(
                    &index.routed_shard(searchable.routing.unwrap_or(searchable.id)),
                )
            }) {
                continue;
            }
            // A search taken against a POINT IN TIME sees the documents that reader froze and
            // no others: one written since is in no page of the walk, which is what isolates
            // it from concurrent indexing.
            if asked
                .reader
                .is_some_and(|reader| !reader.holds(&index.index_name, searchable.id))
            {
                continue;
            }
            let visible = (!visibility.fields.is_empty()).then(|| visibility.visible(searchable.source));
            scan.consider(
                &select,
                Considered {
                    index_name: &index.index_name,
                    id: searchable.id,
                    source: visible.as_ref().unwrap_or(searchable.source),
                    version: searchable.version,
                    routing: searchable.routing,
                },
                &reading,
                scoring.as_ref(),
            )?;
        }
    }
    // A remote cluster's documents come with no mappings this domain holds, so their text
    // is analyzed with the default chain — which is what an index with no analysis settings
    // of its own uses.
    let remote_reading = Reading::of(
        state::analysis::IndexAnalysis::default(),
        files,
        &analyzed,
        &select,
        asked,
        &budget,
        None,
    )?;
    for (index_name, id, source) in remote
        .into_iter()
        .filter_map(|pattern| across.resolved.get(pattern))
        .flatten()
    {
        // A remote cluster answers the documents its own search selected; this domain holds
        // no corpus for them, so nothing here re-ranks them.
        scan.consider(
            &select,
            Considered {
                index_name,
                id,
                source,
                // A remote cluster's own search answered the document; the revision it is at
                // is that cluster's to report, and this domain holds none for it.
                version: 0,
                // Nor the routing it was written with: that cluster holds the document.
                routing: None,
            },
            &remote_reading,
            None,
        )?;
    }
    // Taken off the scan before its page is materialised, because the summaries are over
    // every document the query selected rather than over the page.
    let aggregated = ::std::mem::take(&mut scan.aggregating);
    let total = scan.total;
    // What this pass COST is charged against the work the whole client request may do, so a
    // request that fans out into several searches ([`msearch`], [`reindex`]) cannot spend the
    // per-pass budgets over again for each of them ([`Work`]).
    request.work.spend(scan.visited, budget.get());
    let mut page = scan.page();
    // A `knn` asks for the nearest `k` documents, so they are the whole of what such a query
    // selects: the page is ranked by distance already ([`scoring`]), and what lies past the
    // neighbours asked for is in no page and in no total.
    let total = match select.knn_neighbours() {
        Some(neighbours) => {
            page.truncate(neighbours.saturating_sub(from));
            total.min(neighbours)
        }
        None => total,
    };
    Ok((total, page, aggregated))
}

/// What ONE index's documents are read against: the chains and mappings its own settings
/// compose ([`Terms`]), the fields the request reads fragments off it, and what the query
/// asks of each of those fields.
///
/// Resolved once per index, because every document of that index is asked the same questions
/// through the same chains.
pub(super) struct Reading<'r> {
    pub(super) terms: Terms<'r>,
    pub(super) highlighted: search::Highlighted<'r>,
    pub(super) wanted: Wanted,
    /// The document-level security in force on this index, as the ONE selector its
    /// queries compose ([`dls_selector`]): a document it does not select is not the
    /// caller's to see, so the scan counts it in no total and puts it on no page. `None`
    /// where the caller's roles narrow this index's documents not at all.
    pub(super) admits: Option<Selector>,
}

impl<'r> Reading<'r> {
    /// What the index whose mappings are `analysis` is read against.
    ///
    /// `admits` is the document-level narrowing in force on that index: its own clauses are
    /// analyzed through the index's chains alongside the request's, because the narrowing is
    /// asked of every document the scan reaches exactly as the query is.
    pub(super) fn of(
        analysis: state::analysis::IndexAnalysis,
        files: &state::analysis::PackageFiles,
        analyzed: &BTreeSet<(String, String)>,
        select: &Selector,
        asked: &'r Answering<'r>,
        budget: &'r ::std::cell::Cell<usize>,
        admits: Option<Selector>,
    ) -> Result<Self, Box<RtResponse>> {
        let highlighted = asked.highlighting.of_index(&analysis);
        let mut clauses = analyzed.clone();
        if let Some(admits) = &admits {
            admits.analyzed_clauses(&mut clauses);
        }
        // The fields whose own INDEXED TERMS are read without a clause text to analyze — the
        // fields a `prefix` compares against, and the fields a highlight reads fragments off
        // — need the chain that produced those terms resolved, and nothing else of them.
        let mut indexed = highlighted.fields();
        select.indexed_fields(&mut indexed);
        if let Some(admits) = &admits {
            admits.indexed_fields(&mut indexed);
        }
        let terms = Terms::of(analysis, files, &clauses, &indexed, budget)?;
        let mut wanted = Wanted::new();
        if !asked.highlighting.is_empty() {
            select.wanted(&terms, &mut wanted);
        }
        Ok(Self {
            terms,
            highlighted,
            wanted,
            admits,
        })
    }
}

/// The sentence the engine refuses a value a date field reads no instant from with, naming
/// the value and the format set it was read against.
pub(super) fn unreadable_date(value: &str) -> String {
    format!(
        "failed to parse date field [{value}] with format [{}]",
        state::date_values::DEFAULT_FORMATS
    )
}

/// The fields the indexes `named` MAP, which is the set a field pattern a query carries
/// expands against ([`Selector::expanded`]).
///
/// The union over the indexes the request reads, de-duplicated, and bounded by
/// [`MAX_MATCHED_FIELDS`]: a pattern is asked of every field it names of every document the
/// scan reaches, so the breadth it can reach is a constant rather than the mapping document a
/// caller wrote times the indexes a path names. A field one index of the set maps and another
/// does not is simply held by no document of that other index, so asking it there selects
/// nothing.
pub(super) fn mapped_fields(domain: &Domain, named: &BTreeSet<&str>) -> Vec<String> {
    let mut fields: BTreeSet<String> = BTreeSet::new();
    for index in named.iter().filter_map(|name| domain.indexes.get(*name)) {
        if fields.len() >= MAX_MATCHED_FIELDS {
            break;
        }
        fields.extend(state::analysis::IndexAnalysis::of(&index.schema).mapped_fields());
    }
    fields.into_iter().take(MAX_MATCHED_FIELDS).collect()
}

/// The sentence the engine refuses a sort or an aggregation on an analyzed text field with:
/// such a field holds only the terms of its analysis, and ordering or bucketing documents by
/// it needs a value per document, which its mapping has to switch on.
pub(super) fn fielddata_disabled(field: &str) -> String {
    format!(
        "Text fields are not optimised for operations that require per-document field data \
         like aggregations and sorting, so these operations are disabled by default. Please use \
         a keyword field instead. Alternatively, set fielddata=true on [{field}] in order to \
         load field data by uninverting the inverted index. Note that this can use significant \
         memory."
    )
}

/// The refusal a search whose shards all failed answers: the engine runs a query per shard,
/// so a condition one index's own mappings decide is reported as every shard of it having
/// failed, with that condition as the cause rather than as the failure itself.
pub(super) fn all_shards_failed(index_name: &str, error_type: &str, reason: &str) -> RtResponse {
    let cause = json!({ "type": error_type, "reason": reason });
    rendered(
        400,
        &json!({
            "error": {
                "root_cause": [cause.clone()],
                "type": SEARCH_PHASE_EXECUTION_EXCEPTION,
                "reason": "all shards failed",
                "phase": "query",
                "grouped": true,
                "failed_shards": [{
                    "shard": 0,
                    "index": index_name,
                    "reason": cause.clone(),
                }],
                "caused_by": cause,
            },
            "status": 400,
        }),
    )
}

/// The engine's error type for a search no shard could answer.
pub(super) const SEARCH_PHASE_EXECUTION_EXCEPTION: &str = "search_phase_execution_exception";

/// The member a search pages by the ORDER's own values under, rather than by an offset into
/// the result set.
const SEARCH_AFTER: &str = "search_after";

/// How many values one `search_after` may name: one per sort key at most
/// ([`search::MAX_SORT_KEYS`]), since each is compared against the key beside it.
const MAX_SEARCH_AFTER_VALUES: usize = search::MAX_SORT_KEYS;

/// One scan of the selected indexes: how many documents matched, and the page the request
/// asked for.
///
/// Only the page is MATERIALISED — with an order, the candidates for it, which is twice that
/// page at most — so what one request allocates is bounded by the `from + size` it asked for
/// and not by the documents it scans; the documents visited are bounded by
/// [`MAX_DOCUMENTS_VISITED`] over the whole scan, local and remote together, and the document
/// text ANALYZED by [`MAX_ANALYZED_BYTES`] — which is what bounds the product of the two
/// factors a search multiplies, the documents it scans and the analyzed clauses it carries.
pub(super) struct Scan<'s> {
    pub(super) from: usize,
    pub(super) size: usize,
    pub(super) visited: usize,
    pub(super) total: usize,
    /// The page, or — where the request named an order, or where the hits are ranked by
    /// relevance — the candidates for it, which [`Self::trimmed`] keeps bounded by
    /// `from + size`.
    pub(super) page: Vec<Selection>,
    /// The order the request asked for, which decides whether a selected document is kept
    /// where the scan reached it or ranked against the ones reached before it.
    pub(super) sorting: &'s search::Sorting,
    /// Whether the page is the MOST RELEVANT documents: what a search that named no order of
    /// its own answers, where a document's own score ranks it ([`scoring`]).
    pub(super) relevance: bool,
    /// The sort values the page starts AFTER, where the request named them: a document whose
    /// own values are at or before them belongs to a page the client already has.
    pub(super) after: Option<Vec<Value>>,
    /// The summaries the request asked OVER the documents it selects, which every selected
    /// document is read into — the page it asked for is not what they are computed from.
    pub(super) aggregating: aggregations::Aggregations,
}

/// ONE document the scan reaches, as the view it is read from holds it: where it lives, the
/// source that view publishes for it and the revision that source was written under.
///
/// Held together because they are one document: a hit reports all three, so nothing can
/// report the source of one document beside the revision of another.
#[derive(Debug, Clone, Copy)]
pub(super) struct Considered<'d> {
    pub(super) index_name: &'d str,
    pub(super) id: &'d str,
    pub(super) source: &'d Value,
    pub(super) version: u64,
    /// The `_routing` the document was written with, which a hit reports beside its id
    /// because it is part of the document's own address
    /// ([`state::ingest::IndexedDocument::routing`]); `None` for a document routed by its
    /// id.
    pub(super) routing: Option<&'d str>,
}

impl Scan<'_> {
    /// Count one document, and keep it where it belongs on the page the request asked for.
    pub(super) fn consider(
        &mut self,
        select: &Selector,
        document: Considered<'_>,
        reading: &Reading<'_>,
        scoring: Option<&scoring::Scoring>,
    ) -> Result<(), Box<RtResponse>> {
        let Considered {
            index_name,
            id,
            source,
            version,
            routing,
        } = document;
        let terms = &reading.terms;
        self.visited = self.visited.saturating_add(1);
        if self.visited > MAX_DOCUMENTS_VISITED {
            return Err(Box::new(error(
                400,
                ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                &format!("a request may visit at most {MAX_DOCUMENTS_VISITED} documents"),
            )));
        }
        let selected = select.matches(id, source, terms)
            // The document-level security in force is asked of the document too, and a
            // document it does not admit is not selected at all: it is counted in no total,
            // reported on no page and read into no aggregation, which is what makes it
            // indistinguishable from one the index does not hold.
            && reading
                .admits
                .as_ref()
                .is_none_or(|admits| admits.matches(id, source, terms));
        // The budget the scan's analyses share is CHARGED and CHECKED where each analysis
        // happens ([`charged`]), so nothing past it is ever analyzed; this is where a scan
        // that reached it is refused, rather than answering from a document pass that
        // stopped halfway through its clauses.
        if terms.analyzed() > MAX_ANALYZED_BYTES {
            return Err(Box::new(error(
                400,
                ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                &format!("a request may analyze at most {MAX_ANALYZED_BYTES} bytes of text"),
            )));
        }
        if !selected {
            return Ok(());
        }
        let ordinal = self.total;
        self.total = self.total.saturating_add(1);
        // Every selected document is read into the summaries the request asked for, whether
        // or not it lands on the page: an aggregation is over the documents the query
        // matched.
        self.aggregating.consider(terms, source)?;
        let limit = self.from.saturating_add(self.size);
        // Without an order and without ranking, the page is the window of the scan's own
        // sequence, so a document outside it is counted and dropped; with either, every
        // selected document is a candidate for the page until the ranking says it is not.
        if self.sorting.is_empty() && !self.relevance {
            if ordinal < self.from || self.page.len() >= self.size {
                return Ok(());
            }
        } else if limit == 0 {
            return Ok(());
        }
        // How RELEVANT the query found this document, computed from the corpus of the index
        // it is in ([`scoring`]) — which is what a `_score` sort key reads, what ranks the
        // page where the request named no order, and what `explain` reports the arithmetic
        // of.
        let scored = scoring.map(|scoring| scoring.scored(select, id, source, terms, ordinal));
        let score = scored
            .as_ref()
            .map_or(search::MATCH_SCORE, |scored| scored.value);
        let sort = self.sorting.values(terms, source, ordinal, score);
        // A request paging by the ORDER's own values answers the documents after the ones it
        // named: a document at or before them is on a page the client already has, and is
        // counted in the total and read into the aggregations all the same — `search_after`
        // chooses the page, not the documents the query selected.
        if let Some(after) = &self.after {
            if self.sorting.is_empty()
                || self.sorting.compare(&sort, after) != ::std::cmp::Ordering::Greater
            {
                return Ok(());
            }
        }
        // The fragments are built where the document is REACHED, because they are read
        // through the chains of the index being scanned, and each document's text is
        // therefore analyzed for them at most once — charged, like every other analysis of
        // this scan, against the budget it shares.
        let highlight = reading
            .highlighted
            .fragments(terms, &reading.wanted, source);
        self.page.push(Selection {
            hit: (index_name.to_string(), id.to_string(), source.clone()),
            score,
            explanation: scored.and_then(|scored| scored.explanation),
            version,
            routing: routing.map(str::to_string),
            ordinal,
            sort,
            highlight,
        });
        // Twice the page is what the candidates are allowed to grow to before they are
        // ranked and cut back to it, so the ordering costs one sort per page's worth of
        // candidates rather than one per document, and what is held is a constant times the
        // page the request asked for.
        if (!self.sorting.is_empty() || self.relevance) && self.page.len() >= limit.saturating_mul(2) {
            self.trimmed(limit);
        }
        Ok(())
    }

    /// How two selected documents RANK against one another: by the order the request named,
    /// and — where it named none — most relevant first, with a tie broken by the order the
    /// scan reached them in.
    ///
    /// That tie-break is what makes one result set one page on every read: two documents the
    /// similarity scores alike are answered in index then id order, the sequence the scan
    /// itself walks.
    fn ranked(&self, one: &Selection, other: &Selection) -> ::std::cmp::Ordering {
        if !self.sorting.is_empty() {
            return self.sorting.compare(&one.sort, &other.sort);
        }
        other
            .score
            .partial_cmp(&one.score)
            .unwrap_or(::std::cmp::Ordering::Equal)
            .then_with(|| one.ordinal.cmp(&other.ordinal))
    }

    /// Rank the candidates and keep the best `limit` of them.
    ///
    /// A STABLE sort, so documents whose keys compare equal keep the order the scan reached
    /// them in — index then id — and a page of them is the same page on every read.
    pub(super) fn trimmed(&mut self, limit: usize) {
        let mut page = ::std::mem::take(&mut self.page);
        page.sort_by(|one, other| self.ranked(one, other));
        page.truncate(limit);
        self.page = page;
    }

    /// The page this scan answers with: the window the request asked for, taken from the
    /// ranked candidates where it named an order or where the hits are ranked by relevance.
    pub(super) fn page(mut self) -> Vec<Selection> {
        if self.sorting.is_empty() && !self.relevance {
            return self.page;
        }
        let limit = self.from.saturating_add(self.size);
        self.trimmed(limit);
        self.page.drain(..self.from.min(self.page.len()));
        self.page
    }
}

/// How the index being scanned turns a field's text into TERMS — the chain a `match` clause
/// on that field is evaluated over, for the query's text and the document's alike.
///
/// Resolved once per index, and each CHAIN built once per index whatever the clauses: a field
/// names its analyzer, and many fields commonly name one analyzer, so what is kept per field
/// is that NAME and the chains are held beside them under it. That is what keeps the work of
/// one request the number of clauses it carries rather than their product with the
/// dictionaries those chains read — a chain carries its whole stop-word or synonym set.
///
/// The QUERY's own text is analyzed here too, once per clause, since a clause asks the same
/// question of every document; a DOCUMENT's text is analyzed as the scan reaches it. BOTH
/// are charged against the budget the WHOLE scan shares ([`MAX_ANALYZED_BYTES`]) — which is
/// why that budget is borrowed from the scan rather than held per index: the chains are
/// resolved once per index the request names, so without one shared allowance a request
/// naming every index would analyze its own clause texts over again per index.
///
/// The two chains a mapping may name are kept apart: the one a query's text goes through and
/// the one the field's own text went through. A field the index holds its values WHOLE for (a
/// keyword, a number, a date) has no entry, because a `match` on such a field is not analyzed
/// at all. An analyzer the index names that this engine cannot BUILD is not replaced by
/// another chain: the request is refused with what could not be built, exactly as the
/// analyze API refuses it.
pub(super) struct Terms<'a> {
    /// What the index being scanned MAPS, which is what decides where a field takes its
    /// values from ([`state::analysis::IndexAnalysis::source_field`]) and whether they are
    /// analyzed at all.
    pub(super) analysis: state::analysis::IndexAnalysis,
    /// The field -> the name of the chain the DOCUMENT's text went through.
    pub(super) indexing: BTreeMap<String, String>,
    /// The chains those names stand for, each built once.
    pub(super) chains: BTreeMap<String, state::analysis::Analyzer>,
    /// The field -> the text each clause asks about -> the terms that text produces
    /// through the chain a QUERY's text goes through for that field.
    pub(super) queries: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    /// How much of the scan's analysis budget has been spent, on query text and on document
    /// text alike ([`MAX_ANALYZED_BYTES`]) — the scan's own counter, shared by every index
    /// it reaches.
    pub(super) spent: &'a ::std::cell::Cell<usize>,
}

impl<'a> Terms<'a> {
    /// The chains the index whose schema is `schema` resolves for `clauses`, and the terms
    /// each clause's own text produces through them.
    ///
    /// Refused past [`MAX_CHAINS_PER_INDEX`] distinct chains: each carries its own
    /// dictionary, so that bound is what keeps the memory one query's resolution costs a
    /// product of constants rather than a number the query chooses. Refused too past the
    /// scan's own analysis budget ([`charged`]), which the clause texts analyzed here draw
    /// down along with the document text the scan goes on to analyze: the chains are
    /// resolved once per index the request names, so the clause texts of a request naming
    /// many indexes are analyzed once per index and that work is bounded here. Refused too
    /// for a chain this engine cannot build — a tokenizer or filter nothing registers, or a
    /// configuration it cannot run — since answering from another chain's terms would be
    /// answering a question the caller did not ask.
    pub(super) fn of(
        analysis: state::analysis::IndexAnalysis,
        files: &state::analysis::PackageFiles,
        clauses: &BTreeSet<(String, String)>,
        highlighted: &BTreeSet<String>,
        spent: &'a ::std::cell::Cell<usize>,
    ) -> Result<Self, Box<RtResponse>> {
        let mut searching: BTreeMap<String, String> = BTreeMap::new();
        let mut indexing = BTreeMap::new();
        let mut chains: BTreeMap<String, state::analysis::Analyzer> = BTreeMap::new();
        let mut queries: BTreeMap<String, BTreeMap<String, Vec<String>>> = BTreeMap::new();
        // A field a HIGHLIGHT reads fragments off is analyzed as the index indexed it, so
        // its indexing chain is resolved here beside the clauses' — under the same bounds,
        // since it is the same work.
        let resolved: Vec<(&String, Option<&String>)> = clauses
            .iter()
            .map(|(field, text)| (field, Some(text)))
            .chain(highlighted.iter().map(|field| (field, None)))
            .collect();
        for (field, text) in resolved {
            if analysis.holds_whole_values(field) {
                continue;
            }
            for (search, into) in [(true, &mut searching), (false, &mut indexing)] {
                let named = match analysis.field_analyzer_name(field, search) {
                    Ok(named) => named,
                    // A field the mappings do not map is analyzed by the index's own
                    // default chain, exactly as the text field a write would dynamically
                    // map is.
                    Err(state::analysis::Unresolved::Field(_)) => {
                        state::analysis::DEFAULT_ANALYZER.to_string()
                    }
                    Err(unresolved) => return Err(unresolved_chain(&unresolved)),
                };
                if !chains.contains_key(&named) {
                    if chains.len() >= MAX_CHAINS_PER_INDEX {
                        return Err(Box::new(error(
                            400,
                            ingest::ILLEGAL_ARGUMENT_EXCEPTION,
                            &format!(
                                "a request may analyze through at most \
                                 {MAX_CHAINS_PER_INDEX} analyzers of one index"
                            ),
                        )));
                    }
                    let chain = analysis
                        .analyzer(&named, files)
                        .map_err(|unresolved| unresolved_chain(&unresolved))?;
                    chains.insert(named.clone(), chain);
                }
                into.insert(field.clone(), named);
            }
            let (Some(text), Some(chain)) = (
                text,
                searching.get(field).and_then(|named| chains.get(named)),
            ) else {
                continue;
            };
            // The clause's own text costs what analyzing it costs, charged against the
            // one allowance the whole scan shares BEFORE the analysis is performed.
            charged(spent, text)?;
            queries
                .entry(field.clone())
                .or_default()
                .insert(text.clone(), chain.terms(text));
        }
        Ok(Self {
            analysis,
            indexing,
            chains,
            queries,
            spent,
        })
    }

    /// Whether the index holds `field`'s values WHOLE rather than as the terms of an
    /// analysis — which is what decides how a clause, a sort key and a fragment all read it.
    pub(super) fn holds_whole_values(&self, field: &str) -> bool {
        self.analysis.holds_whole_values(field)
    }

    /// The TYPE the index maps `field` as, which is what decides how a clause COMPARES its
    /// values — an instant as an instant, a number as a number — rather than how it analyzes
    /// them.
    pub(super) fn mapped_type(&self, field: &str) -> Option<&str> {
        self.analysis.mapped_type(field)
    }

    /// The `nested` object field `field` sits under, where the index maps one above it —
    /// which is what decides whether a clause reads its values at all
    /// ([`state::analysis::IndexAnalysis::nested_path`]).
    pub(super) fn nested_path(&self, field: &str) -> Option<String> {
        self.analysis.nested_path(field)
    }

    /// The SIMILARITY the index names for `field`, which is what decides how a matching
    /// document's relevance to a term of that field is weighed ([`scoring`]); `None` where
    /// the field names none, which is the engine's default similarity.
    pub(super) fn similarity(&self, field: &str) -> Option<&str> {
        self.analysis
            .field(field)?
            .get(scoring::SIMILARITY)?
            .as_str()
    }

    /// The values the document `source` holds for `field`, as scalars — the index's own
    /// reading of them ([`state::analysis::IndexAnalysis::held`]), so a sort key, an
    /// aggregation, a clause and a script field all read one field the same way.
    pub(super) fn held(&self, source: &Value, field: &str) -> Vec<Value> {
        self.analysis.held(source, field)
    }

    /// Those values as the TEXTS a term is compared against.
    pub(super) fn texts(&self, source: &Value, field: &str) -> Vec<String> {
        self.held(source, field).iter().map(scalar_text).collect()
    }

    /// The terms the QUERY's text produces for `field`, analyzed once when this index's
    /// chains were resolved; `None` where that field holds its values whole.
    pub(super) fn query(&self, field: &str, text: &str) -> Option<&[String]> {
        self.queries.get(field)?.get(text).map(Vec::as_slice)
    }

    /// The terms a DOCUMENT's text produces for `field`, or `None` where that field holds
    /// its values whole.
    ///
    /// The scan's analysis budget is charged AND CHECKED here, where the work is done: an
    /// analysis that would take the scan past [`MAX_ANALYZED_BYTES`] is not performed at
    /// all, and the scan is marked exhausted so [`Scan::consider`] refuses the request
    /// instead of answering from a document pass that stopped halfway. Nothing past the
    /// budget is analyzed, however many clauses one document's pass carries.
    pub(super) fn document(&self, field: &str, text: &str) -> Option<Vec<String>> {
        Some(
            self.analyzed_tokens(field, text)?
                .into_iter()
                .map(|token| token.token)
                .collect(),
        )
    }

    /// The TOKENS a DOCUMENT's text produces for `field` — each with the span of the text it
    /// came from, which is what a fragment wraps — or `None` where that field holds its
    /// values whole.
    ///
    /// Charged against the same budget, in the same way, as the terms a clause compares: it
    /// is the same analysis.
    pub(super) fn analyzed_tokens(&self, field: &str, text: &str) -> Option<Vec<state::analysis::Token>> {
        let chain = self.chains.get(self.indexing.get(field)?)?;
        if charged(self.spent, text).is_err() {
            return Some(Vec::new());
        }
        Some(chain.analyze(text))
    }

    /// How much of this scan's budget the text analyzed so far has cost.
    pub(super) fn analyzed(&self) -> usize {
        self.spent.get()
    }
}
