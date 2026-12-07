Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 776fcd888c4708c9f16f8c2227c57e3d2c037512

# exportDataCutoffTime is published as the export's future completion instant although the exported data is a snapshot taken at the start call

_Filed: 2026-12-07T05:05:06Z_
_Operation: GetExport | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `776fcd888c4708c9f16f8c2227c57e3d2c037512`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

A completed export publishes `exportDataCutoffTime` = `succeeded_due_at`, i.e. the instant the clock makes the SUCCEEDED move due — which `count_export_moves_from` schedules as SUCCEEDED_SPAN (700 ms) AFTER the start call finished writing. The data the export actually carries, however, is serialized in `StartDomainExport`'s lock block, off the domain record as it stands at the START of the call, and is written verbatim after the guard is dropped; the domain is never re-read at completion.

So every item written into the exported domain between the start's snapshot and the published cutoff (a window of at least SUCCEEDED_SPAN) is absent from the export's data objects, while the cutoff this operation publishes tells the client those items are present. The model sentence for the member states exactly that guarantee, and the crate's own comment on the line that sets the value quotes that sentence while setting a value the write cannot honour. Either the published cutoff has to be the instant the items were serialized (the start's own snapshot instant), or the data has to be read at the completion instant it publishes; today GetExport reports a cutoff the exported bytes do not satisfy.

## Evidence

Smithy, GetExportResponse$exportDataCutoffTime (smithy_query query="doc" shape="GetExportResponse" member="exportDataCutoffTime"):
"The timestamp indicating the cutoff point for data inclusion in the export.\n    All data inserted or modified before this time will be present in the exported data.\n    Data insertions or modifications after this timestamp may or may not be present in the export."

The value published — services/service-com-amazonaws-simpledbv2-simpledbv2/src/state.rs:241-244 (inside `StoredExport::settle`, on the IN_PROGRESS -> SUCCEEDED move):
```
            // "All data inserted or modified before this time will be present in the
            // exported data": the cutoff is the instant the export finished, which is
            // when the clock made the move due, not when somebody looked.
            self.export_data_cutoff_time = Some(self.succeeded_due_at);
```
That instant is scheduled AFTER the start's write, 700 ms into the future — src/state.rs:595-603:
```
    pub fn count_export_moves_from(&mut self, export_arn: &str, from: SystemTime) {
        ...
        export.succeeded_due_at = from.checked_add(SUCCEEDED_SPAN).unwrap_or(from);
```
with src/state.rs:97: `pub const SUCCEEDED_SPAN: Duration = Duration::from_millis(700);`
and the handler calling it with the instant the write finished — src/ops/start_domain_export.rs:408-410:
```
            let mut store = state.lock();
            store.count_export_moves_from(&export_arn, ::std::time::SystemTime::now());
```
But the exported bytes are a snapshot taken at the START, inside the lock block, and never re-read — src/ops/start_domain_export.rs:379-384:
```
            let destination = crate::state::domain_export_run::ExportDestination::of(&record);
            let objects = store
                .domain(&record.domain_name)
                .map(|domain| crate::state::domain_export_run::export_objects(&record, domain))
                .unwrap_or_default();
```
and src/ops/start_domain_export.rs:401-403 writes exactly those objects:
```
        let refused =
            crate::state::domain_export_run::run_export(ctx, &region, &destination, &objects)
                .await;
```
GetExport then reports the stored value — src/ops/get_export.rs:230-232:
```
            export_data_cutoff_time: export
                .export_data_cutoff_time
                .map(::aws_smithy_types::DateTime::from),
```
Test coverage does not pin the contradicted half: tests/all/domain_export_lifecycle.rs:1113-1117 only asserts the cutoff is not BEFORE the request —
```
    assert!(
        cutoff >= requested_at,
        "case a completed export: the cutoff must not precede the request; requestedAt \
         {requested_at}, cutoff {cutoff}"
    );
```
and tests/all/export_items_count.rs:146 only writes an attribute AFTER the export completed (`// A write made AFTER the export completed changes neither half`), so no test exercises a write inside the cutoff window.

## Steps to Reproduce

1. Run an emulator serving both this service and Amazon S3, create the bucket, and create a SimpleDB domain on the 2009-04-15 wire (`CreateDomain`), then write one item with `PutAttributes`.
2. Call `StartDomainExport` for that domain and note `requestedAt` and `exportArn`.
3. Within ~700 ms of the start returning, write a SECOND item into the same domain with the 2009-04-15 `PutAttributes` (note the wall-clock instant of this write).
4. Poll `GetExport` until `exportStatus` is `SUCCEEDED` and read `exportDataCutoffTime`: it is the start-completion instant + 700 ms, i.e. LATER than the second write.
5. List the bucket under the prefix the start named and fetch the export's data object (`.../data/dataFile_1_1.json`): it holds only the first item, so an item inserted BEFORE the published cutoff is not present in the exported data, contradicting "All data inserted or modified before this time will be present in the exported data".
