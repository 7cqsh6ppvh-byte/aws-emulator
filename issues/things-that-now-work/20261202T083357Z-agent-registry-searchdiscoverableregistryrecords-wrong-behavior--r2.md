Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 34001445ac9437b95d92902a8b435bcb8e5bf749

# A record's custom-metadata text is ranked in HashMap iteration order under the per-record text budget, an order the crate itself says does not exist

_Filed: 2026-12-02T08:33:57Z_
_Operation: SearchDiscoverableRegistryRecords | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `34001445ac9437b95d92902a8b435bcb8e5bf749`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`SearchDiscoverableRegistryRecords` ranks a query against five text sources per record under ONE byte budget (`MAX_RANKED_TEXT_BYTES = 4096`), read in a fixed field order, and the LAST source is the record's custom-metadata text. `RankedText::field` stops reading as soon as the budget is spent ("the values past a spent budget are not read at all"), so WHICH custom-metadata values a search reads is decided by the order `metadata_text` yields them in — and `metadata_text` yields them by iterating `Document::Object(entries).values()`, i.e. a `std::collections::HashMap`.

The crate states in its own state module that this order does not exist: `search_page::canonical_document` sorts an object's keys precisely "because a `Document` object is an unordered map". `metadata_text`'s own doc nevertheless claims the values are "borrowed in the order the document holds them", and the handler claims the ranking is what "makes a repeated search answer in the same order".

Consequence: once the budget is exhausted part-way through a record's metadata (the common case for a record carrying a sizeable descriptor payload — `DescriptorData` is modelled up to 102400 bytes, read BEFORE the metadata), which metadata values contribute to `keyword_rank` and to `similarity` depends on a hash order. Two records holding identical metadata can be ranked differently or can differ in whether they match at all, and the same record re-created (a different `HashMap` instance, a restarted process) can flip between matching and not matching the same `searchQuery`. The emulator's answer to one unchanged request is therefore not reproducible, which is the opposite of what the handler's ordering comment promises. The fix is the one the crate already applies on the fingerprint path: read the metadata entries in key order.

## Evidence

The budget-cut read, in HashMap order — `services/service-com-amazonaws-agentregistry-agentregistry/src/ops/search_discoverable_registry_records.rs:587-609`:

    /// The custom-metadata TEXT values of a record, borrowed in the order the document holds
    /// them and read only as far as the ranking's budget reaches.
    fn metadata_text(custom_metadata: Option<&Document>) -> impl Iterator<Item = &str> + '_ {
        let entries = match custom_metadata {
            Some(Document::Object(entries)) => Some(entries),
            _ => None,
        };
        entries
            .into_iter()
            .flat_map(|entries| entries.values())

The budget that makes the order observable — same file, `:564-584`:

    /// The text values of ONE field, folded to lower case and cut at what is left of the
    /// budget: a value is read up to the last character boundary the budget reaches, and
    /// the values past a spent budget are not read at all
    fn field<'a>(&mut self, values: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        let mut read = Vec::new();
        for value in values {
            if self.remaining == 0 {
                break;
            }

and `:527` `const MAX_RANKED_TEXT_BYTES: usize = 4096;`, with the metadata read LAST at `:546` (`text.field(metadata_text(record.custom_metadata.as_ref()))`).

The same crate, stating that a `Document` object has no such order and normalising it for exactly that reason — `services/service-com-amazonaws-agentregistry-agentregistry/src/state/search_page.rs:204-206`:

    /// A filter expression's canonical text: an object's members in KEY ORDER, because a
    /// `Document` object is an unordered map — so one filter expression has one text whatever
    /// order a request wrote its members in

The rule the code under it breaks — `src/ops/search_discoverable_registry_records.rs:291-295`:

    // "ordered by relevance": the most specific field the query matched first, then
    // the closest to the query. The sort is stable, so records a method ranks equally
    // keep the record-id order they were ranked in above — which is what lets a page
    // resume exactly where the previous one stopped, and what makes a repeated search
    // answer in the same order.

Corroboration that the container really is a `HashMap` (other crates in this tree state it): `services/service-com-amazonaws-wellarchitected-wellarchitectedapiservicelambda/src/state/refusals.rs:174` — "Members are emitted in SORTED key order. `Document::Object` is a `HashMap`, ..." — and `services/service-com-amazonaws-bedrockagent-amazonbedrockagentbuildtimelambda/src/state.rs:1673` — "`Document::Object` is a `HashMap`, whose own iteration order says nothing".

Test coverage: the budget is pinned only over a SINGLE descriptor value (`tests/all/discovery_read_path.rs:3591` `a_search_reads_a_bounded_prefix_of_one_record_s_text`, whose rows seed one `custom` descriptor payload and no metadata), and the metadata-text test (`tests/all/discovery_read_path.rs:3365`) stays well inside the budget, so no test pins which metadata values the budget reaches — the order dependence is uncovered.

## Steps to Reproduce

1. Through the Agent Registry control plane, create a registry with a custom-metadata schema configured, then create and approve two records that differ only in record id: give each a `custom` descriptor whose `data` is ~3900 bytes of filler (so the 4096-byte ranking budget is nearly spent before the metadata is read) and the SAME `customMetadata` object carrying several ~100-character string values, exactly one of which contains the distinctive term `widgetterm`.
2. POST `/discoverable-records-search` with `{"searchQuery": "widgetterm", "registryIds": ["<registryId>"], "searchType": "KEYWORD", "maxResults": 20}`.
3. Observe that whether a record is returned depends on whether the metadata value carrying `widgetterm` happened to be yielded before the remaining budget ran out: the two records holding identical metadata need not agree.
4. Delete and re-create the same record (or restart the emulator process and re-seed it) and repeat the same search: the answer can flip, because `Document::Object` is a `HashMap` and a new instance can iterate the same keys in a different order.
5. Contrast with `src/state/search_page.rs:213-253`, where the same crate walks a `Document` object in sorted key order so that one expression always has one canonical text.
