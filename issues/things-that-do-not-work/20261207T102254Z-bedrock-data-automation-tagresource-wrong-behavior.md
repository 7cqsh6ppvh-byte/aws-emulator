Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: c7bcc78d3547fbc300efc0394c21d68f63db2ac9

# The tagging surface resolves a data-automation-library ARN without settling the library removals the clock has already made due

_Filed: 2026-12-07T10:22:54Z_
_Operation: TagResource | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `c7bcc78d3547fbc300efc0394c21d68f63db2ac9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

All three tagging operations resolve a `resourceARN` through `ServiceState::resource_tags` / `resource_tags_mut`, which look a `data-automation-library` ARN up directly in `self.libraries` and never call `settle_library_deletions` / `live_library`. The state module states the opposite rule: `live_library` is "the ONE lookup every operation that resolves a `libraryArn` takes, so a library whose deletion has settled resolves to nothing on every path", and `remove_library` exists so that "nothing in the store outlives what it points at". Every other handler that resolves a library ARN takes that lookup (GetDataAutomationLibrary, UpdateDataAutomationLibrary, DeleteDataAutomationLibrary, ListDataAutomationLibraries, the entity and ingestion-job surface); the tagging handlers do not.

Two consequences, both from this one cause:

1. After `DeleteDataAutomationLibrary` and once `LIBRARY_DELETION_SPAN` has elapsed, `ListTagsForResource` on that library ARN still answers 200 with the library's tag list, although the library resolves to nothing for every other read. Its own handler comment promises the opposite: the refusal is "never an empty list, which would say the resource exists and carries nothing" — here it reports a whole tag list for a resource that no longer exists.
2. `TagResource` / `UntagResource` on the same ARN answer 200 and WRITE to `library.tags`; the next call that resolves any library ARN runs `settle_library_deletions`, removes the record and discards that write. The same holds for the `data-automation-library-ingestion-job` ARNs of that library, whose records `remove_library` releases with it.

Because the settlement is performed by whichever call happens to touch the store first, two reads at the same instant disagree about whether the library exists depending on which operation is called — exactly the drift `library_deletion` says it is single-homed to prevent.

## Evidence

Both sides are in this crate.

The rule — `src/state/library_deletion.rs:165-175`:
```
/// The library `library_arn` names as of `now`, once every removal the clock has made
/// due is materialised — the ONE lookup every operation that resolves a `libraryArn`
/// takes, so a library whose deletion has settled resolves to nothing on every path.
pub fn live_library(&mut self, library_arn: &str, now: SystemTime) -> Option<&DataAutomationLibraryRecord> {
    self.settle_library_deletions(now);
    self.libraries.get(library_arn)
}
```
and `src/state/library_deletion.rs:142-146`: "Forget one library entirely: the record, its `libraryName` reservation, the create tokens that resolve to it, and the ingestion jobs that were submitted against it (with their own submission tokens) — ... nothing in the store outlives what it points at."

The code that skips it — `src/state/tagging.rs:166-168` (read) and `src/state/tagging.rs:184-186` (write):
```
if let Some(library) = self.libraries.get(resource_arn) {
    return Some(&library.tags);
}
...
if let Some(library) = self.libraries.get_mut(resource_arn) {
    return Some(&mut library.tags);
}
```
Neither function takes a `now` nor calls `settle_library_deletions`.

The handlers that call them hold the lock and resolve nothing else: `src/ops/tag_resource.rs:162-170` (`store.resource_tags_mut(&input.resource_arn)`), `src/ops/untag_resource.rs:159-167`, `src/ops/list_tags_for_resource.rs:166-172`, whose comment reads "an ARN this store holds no resource under has no tags to report: the modelled `ResourceNotFoundException` ... never an empty list, which would say the resource exists and carries nothing".

The siblings that do settle: `src/ops/get_data_automation_library.rs:169-170` `store.live_library(&input.library_arn, ::std::time::SystemTime::now())`; `src/ops/list_data_automation_libraries.rs:164` `store.settle_library_deletions(::std::time::SystemTime::now());`; `src/ops/get_data_automation_library_ingestion_job.rs:176`; `src/ops/list_data_automation_library_entities.rs:189`.

Test coverage: `tests/all/data_automation_library_deletion.rs` exercises the DELETING/settle lifecycle but never calls a tagging operation; `tests/all/resource_tagging.rs:260-278, 365-366` tags a freshly created library and never deletes one — so no existing test pins the behaviour described here.

## Steps to Reproduce

1. Create a library: `PUT /data-automation-libraries/` with `{"libraryName": "lib1", "tags": [{"key":"tier","value":"gold"}]}` — note the returned `libraryArn`.
2. Accept its deletion: `DELETE /data-automation-libraries/{libraryArn}/` (answers 200 with `status: DELETING`).
3. Wait longer than `crate::state::library_deletion::LIBRARY_DELETION_SPAN` (3s) and make NO library/entity/ingestion call in between.
4. `POST /listTagsForResource` with `{"resourceARN": "<libraryArn>"}` — it answers 200 with the stored tag list instead of the 404 `Library <arn> does not exist` the same store owes for that ARN.
5. `POST /tagResource` with `{"resourceARN": "<libraryArn>", "tags": [{"key":"k","value":"v"}]}` — 200.
6. Now `POST /data-automation-libraries/{libraryArn}/` — 404: the record was removed by this call's settlement, so the tag write in step 5 is gone and the 200s in steps 4-5 described a resource that no longer existed.
