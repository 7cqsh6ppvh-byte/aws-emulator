Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: opensearch__sts.index-scoped-multi-get-against-missing-index-rejected
Issue-Key: opensearch__sts.index-scoped-multi-get-against-missing-index-rejected|run#29|AssertionError|assert error.get("index") == missing_index, (
Issue-Commit: 515a8b35f5c88a7c224fbfac891737cef781b31b

# opensearch__sts: a _mget doc entry for a missing index carries only error.type and error.reason — the error object omits `index` (and the rest of the index_not_found_exception detail), so a client cannot tell WHICH index was missing

> _Note: this issue was identified against the code base at commit `515a8b35f5c88a7c224fbfac891737cef781b31b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
MultiGet

## Description
One net-new root cause, grounded in the single failing opensearch__sts check the replay report marked neither ALREADY FILED nor OWNED.

Cause 1 of 1: the per-document error object of an index-scoped multi-get against a never-created index is incomplete.
Failing check: opensearch__sts.index-scoped-multi-get-against-missing-index-rejected.

AWS: recorded behavior only (the domain REST data plane carries no Smithy shape). POST /<index>/_mget against an index that does not exist still answers HTTP 200; the refusal is per document, inside `docs[]`. Each refused entry carries `_index` and `_id`, NO `found` flag and NO `_source`, and an `error` object that is the engine's standard structured exception: `type` = "index_not_found_exception", `reason` = "no such index [<index>]", and the exception's metadata naming the resource — `index` = the missing index name, `index_uuid` = "_na_", `resource.type` = "index_or_alias", `resource.id` = the missing index name — alongside a `root_cause` array holding the same fields. The fixed text is the type string, the "no such index [...]" reason template and the metadata member names; the variable part is the index name, taken from the request path.

Emulator: the response is HTTP 200 and the entry is otherwise right, but the error object is only {"type": "index_not_found_exception", "reason": "no such index [<index>]"} — `error.index` is absent (read as None), and with it the rest of the exception's resource metadata (`index_uuid`, `resource.type`, `resource.id`, `root_cause`). Observed entry: {'_index': '<missing-index>', '_id': '<doc-id>', 'error': {'type': 'index_not_found_exception', 'reason': 'no such index [<missing-index>]'}} — the index name and document id shown in the replay are this run's values; the missing member is the requirement.

Why: a client that handles a partial _mget failure reads the structured members, not the prose: `error.index` is how it attributes the failure to one of the several indices a multi-get can span, and `resource.type`/`resource.id` are how it distinguishes a missing index from a missing alias or a closed index. With only type and reason present, such a client sees a failure it cannot attribute and must fall back to parsing the reason string, or treats the entry as an unknown error and retries the whole batch.

Fix: the _mget handler's per-document error serializer in the domain REST data plane — emit the full index_not_found_exception payload (type, reason, index, index_uuid, resource.type, resource.id and the matching root_cause entry) for a doc entry whose index does not exist, the same structure the engine's other index-not-found refusals carry. Related open issue 20261127T121249Z-opensearch-sts-opensearch-the-domain-data-plane-has-no-mget.md reported _mget as entirely unrouted; the route now answers, so this is the remaining divergence in its refusal shape and is filed separately rather than assumed covered.

Traces (example): opensearch__sts.index-scoped-multi-get-against-missing-index-rejected.

## Evidence
Suite replay against the emulator built from this checkout: 322/368 passed (87.5%). Service opensearch__sts: 1/2 with 1 failure, the one below.

### opensearch__sts
[mismatch] opensearch__sts.index-scoped-multi-get-against-missing-index-rejected
  File "check_opensearch__sts_index_scoped_multi_get_against_missing_index_rejected.py", line 203, in run
  AssertionError: error.index must name the missing index 'sim2real-mgetx-missing', got None: {'_index': 'sim2real-mgetx-missing', '_id': 'present-1', 'error': {'type': 'index_not_found_exception', 'reason': 'no such index [sim2real-mgetx-missing]'}}

  Everything before that assertion passed, so the divergence is narrow: the control PUT answered 201, the control POST /<present>/_mget answered HTTP 200 with docs[0].found = true and the exact _source, the missing-index POST /<missing>/_mget answered HTTP 200 with exactly one doc entry whose _index and _id are right and which carries neither `found` nor `_source`, and error.type and error.reason are exactly 'index_not_found_exception' and 'no such index [<missing-index>]'.
  Expected (AWS): the same entry's error object ALSO carries index = the missing index name (plus index_uuid '_na_', resource.type 'index_or_alias', resource.id = the index name, and a root_cause array repeating them). Actual (emulator): error has only type and reason; error.index is absent.
  The index name 'sim2real-mgetx-missing' and the id 'present-1' are this run's request values filling the template, not part of the requirement.

## Steps to Reproduce
1. git clone the repo and let the behavioral suite build and boot the emulator from it.
2. opensearch.CreateDomain(EngineVersion="OpenSearch_2.11", ClusterConfig={t3.small.search, InstanceCount 1, no dedicated master, no zone awareness}, EBSOptions={gp3, 10 GiB}, AccessPolicies allowing arn:aws:iam::<account>:root on es:* for the domain); poll DescribeDomain until Processing=false with an Endpoint.
3. SigV4('es')-sign PUT https://<Endpoint>/sim2real-present/_doc/present-1 with body {"company":"AnyCompany","page":1} (expect 201).
4. POST https://<Endpoint>/sim2real-missing/_mget with body {"ids":["present-1"]} against an index that was never created.
5. Observe HTTP 200 and docs[0].error = {"type":"index_not_found_exception","reason":"no such index [sim2real-missing]"} with NO "index" member. AWS returns the same type/reason plus index="sim2real-missing", index_uuid="_na_", resource.type="index_or_alias", resource.id="sim2real-missing" and a root_cause array with the same fields.
6. Re-replay opensearch__sts.index-scoped-multi-get-against-missing-index-rejected.
