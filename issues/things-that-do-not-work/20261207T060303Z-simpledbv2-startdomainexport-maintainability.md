Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: f70347bf7b2d3831d6bb10c98f378960772eafd4

# The s3KeyPrefix join rule is implemented twice on StoredExport, so the two copies can drift

_Filed: 2026-12-07T06:03:03Z_
_Operation: StartDomainExport | Class: maintainability_

> _Note: this issue was identified against the code base at commit `f70347bf7b2d3831d6bb10c98f378960772eafd4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

One rule — "the caller's `s3KeyPrefix` is reproduced verbatim and joined to the rendering that follows it with exactly one `/`, and a record that carries no prefix renders the tail alone" — is written out twice, as two separate `match self.s3_key_prefix.as_deref()` branches on the same struct: once in `StoredExport::export_key_prefix` (the key space the export's run WRITES, reached by `StartDomainExport` through `domain_export_run::export_objects`, and by `manifest_key`, `manifest_file_key` and `export_data_key_prefix` on top of it) and once in `StoredExport::reported_manifest_key` (the value `settle` stores into `export_manifest` and `GetExport` publishes). Both sites document the same rule in prose and then restate it in code, so a later change to how the caller's prefix is joined (trimming a trailing separator, collapsing an empty prefix, percent-handling) can be applied to one copy and not the other — and the two copies are exactly the pair whose relationship a previously fixed issue pinned (the published manifest value must NOT be the written manifest key, while both must sit under the SAME caller prefix). Factoring the branch into one private helper on `StoredExport` that both call leaves every byte of every response, and every existing test, unchanged.

## Evidence

Copy 1 — services/service-com-amazonaws-simpledbv2-simpledbv2/src/state.rs:267-284:
```
    /// The caller's prefix is reproduced VERBATIM — never trimmed, never normalised —
    /// and the fixed segment is joined to it with one separator, so a prefix that already
    /// ends in a separator keeps it and the two separators both appear, exactly as the
    /// caller wrote the prefix. A start that named no prefix at all has nothing to join
    /// to, so its key space begins at the fixed segment rather than at an empty one.
    pub fn export_key_prefix(&self) -> String {
        let space = format!(
            "{EXPORT_KEY_SERVICE_SEGMENT}/{id}/{domain}/",
            id = self.export_id,
            domain = self.domain_name,
        );
        match self.s3_key_prefix.as_deref() {
            Some(prefix) => format!("{prefix}/{space}"),
            None => space,
        }
    }
```
Copy 2 — the same branch restated — src/state.rs:315-336:
```
    /// What a finished export PUBLISHES for its `exportManifest` member: ... the
    /// caller's `s3KeyPrefix` verbatim, then [`REPORTED_MANIFEST_SERVICE_SEGMENT`], then
    /// the exported domain, then this export's ARN, then the summary file name.
    pub fn reported_manifest_key(&self) -> String {
        let rendering = format!(
            "{REPORTED_MANIFEST_SERVICE_SEGMENT}/{domain}/{arn}/{MANIFEST_SUMMARY_FILE}",
            domain = self.domain_name,
            arn = self.export_arn,
        );
        match self.s3_key_prefix.as_deref() {
            Some(prefix) => format!("{prefix}/{rendering}"),
            None => rendering,
        }
    }
```
Both copies are reached from `StartDomainExport`'s handler in one call: the written space through src/ops/start_domain_export.rs:379-383 —
```
            let destination = crate::state::domain_export_run::ExportDestination::of(&record);
            let objects = store
                .domain(&record.domain_name)
                .map(|domain| crate::state::domain_export_run::export_objects(&record, domain))
```
and the published rendering through `settle_all` (src/ops/start_domain_export.rs:271 `store.settle_all(now);`), which sets it at src/state.rs:240: `self.export_manifest = Some(self.reported_manifest_key());`

Tests that pin both copies' current output (and so would catch a drift in either, and must stay green after the fix): tests/all/export_manifest_key.rs:113 `a_finished_exports_manifest_key_is_the_summary_file_of_its_own_key_space` and tests/all/export_manifest_key.rs:192 `two_exports_of_one_domain_into_one_prefix_keep_their_own_manifest_keys`; tests/all/export_data_key_space.rs:161 `an_exports_data_objects_are_keyed_inside_its_data_segment`; tests/all/export_artifact_set.rs:170 `an_export_writes_the_layouts_whole_artifact_set_and_nothing_outside_it`; plus the in-crate table tests in src/state/domain_export_run.rs (`stored(prefix)` rows, src/state/domain_export_run.rs:412-433).

## Steps to Reproduce

1. Open services/service-com-amazonaws-simpledbv2-simpledbv2/src/state.rs and read `StoredExport::export_key_prefix` (lines 274-284).
2. Read `StoredExport::reported_manifest_key` (lines 326-336) in the same impl block.
3. Observe the identical `match self.s3_key_prefix.as_deref() { Some(prefix) => format!("{prefix}/{...}"), None => ... }` rule written out twice, each with its own prose restating it.
4. Change the join in one copy only (for example strip a trailing separator from the caller's prefix) and observe that the written keys and the published `exportManifest` now disagree about how the caller's prefix is applied, while nothing in the crate ties the two together.
5. Confirm the intended fix is behaviour-preserving: a single private helper on `StoredExport` that both methods call produces byte-identical values, so tests/all/export_manifest_key.rs, tests/all/export_data_key_space.rs and tests/all/export_artifact_set.rs stay green unchanged.
