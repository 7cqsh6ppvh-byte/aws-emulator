Issue-Source: trace-sweep-divergence
Issue-Trace: location-geofence-batch-delete-reports-unknown-id
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: location-geofence-batch-delete-reports-unknown-id location-geofence-batch-entry-refusals location-geofence-batch-put-and-batch-delete
Issue-Shape-Id: com.amazonaws.location#LocationService
Issue-Key: location|ListGeofences|2xx->2xx|$
Issue-Key: location|ListGeofences|2xx->2xx|$.Entries
Issue-Key: location|ListGeofences|2xx->2xx|$.Entries[*]
Issue-Commit: 3ba10e70324cd09083b2e661b5aeb6da1040504a

# location ListGeofences keeps listing geofences after BatchDeleteGeofence, so a deleted collection never drains

> _Note: this issue was identified against the code base at commit `3ba10e70324cd09083b2e661b5aeb6da1040504a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListGeofences

## Description
THREE causes, one shared fault: `BatchDeleteGeofence` removes nothing from the location crate's geofence store, so every post-delete `ListGeofences` read still enumerates the geofences the caller asked to be erased. On AWS the post-delete listing is the signal a client uses to confirm a batch delete took effect; here the listing path itself is correct (services/service-com-amazonaws-location-locationservice/src/ops/list_geofences.rs is marked IMPLEMENTED and simply projects crate::state::GeofenceCollection::geofences), so the divergence is entirely on the delete side: services/service-com-amazonaws-location-locationservice/src/ops/batch_delete_geofence.rs still carries the '//! SCAFFOLDED, NOT IMPLEMENTED:' marker (lines 4-12) and answers HTTP 501 NotImplemented without touching state.

Related open issues, neither of which covers these three steps: 20261127T194142Z-location-deletes-never-purge-state-so-reads-of.md carries wire replay keys only for GetGeofence / GetDevicePosition / GetDevicePositionHistory reads (Issue-Key: location|GetGeofence|4xx->2xx|..., location|GetDevicePosition|..., location|GetDevicePositionHistory|...), NOT for ListGeofences, so closing it will not re-replay the three listings below; and 20261129T103446Z-location-batchdeletegeofence-stub.md is a behavioral stub issue (Issue-Corpus: simparity-behavioral-aws-v1) that carries NO wire replay key at all. All three causes below must be closed before this issue is submitted.

Cause 1 of 3: ListGeofences after a BatchDeleteGeofence that reports one unknown id still returns the geofences the same call deleted.
AWS: Smithy: ListGeofences POST /geofencing/v0/collections/{CollectionName}/list-geofences, output member Entries (required, ListGeofenceResponseEntryList), @readonly, @paginated(items=Entries); BatchDeleteGeofence POST /geofencing/v0/collections/{CollectionName}/delete-geofences, input GeofenceIds (required, 1..10), output Errors (required). AWS deletes every id it does not report in Errors, so a listing taken afterwards omits each deleted geofence; an unknown id in the same batch is reported per-entry in Errors and does not stop the other ids being removed. When the batch removed every geofence the collection held, the listing is 200 with Entries == [] (an empty list, never a missing member), and an eventually-consistent client may poll it to that empty state.
Emulator: 200 whose Entries still holds the deleted geofence entry in full (GeofenceId, Geometry, Status ACTIVE, CreateTime, UpdateTime) and keeps holding it for the whole polling window — the replay polled 21 times over the 60s cap and the list never drained to 0 items — because the delete answered 501 and persisted nothing.
Why: a client cannot observe that its delete happened: the geofences it asked to erase stay enumerable and keep being treated as live boundaries, and any reconcile/poll loop that waits for the collection to drain spins until it times out instead of completing.
Fix: implement the BatchDeleteGeofence handler so it removes the named ids from the collection's geofence map in the location crate's state (reporting per-entry Errors for ids the collection does not hold); ListGeofences needs no change and will project the empty page on its own.
Traces: location-geofence-batch-delete-reports-unknown-id#task#4.

Cause 2 of 3: the same stale listing after a batch put whose valid entry is later deleted.
AWS: same operations as Cause 1. A BatchPutGeofence that accepts a valid entry and refuses the invalid ones (per-entry Errors) leaves only the accepted geofence stored; after that geofence is deleted the listing answers 200 with no entry for it. The accepted entry here is a polygon whose exterior ring is listed counter-clockwise, which the model requires (Smithy: GeofenceGeometry.Polygon — "The vertices for the exterior ring must be listed in counter-clockwise sequence"), so AWS stores it and the only reason it is absent from the recorded listing is the delete.
Emulator: 200 with an extra Entries element for that geofence (GeofenceId, Polygon geometry, Status ACTIVE, CreateTime/UpdateTime) where AWS returns none.
Why: a caller auditing what survived a mixed batch (which entries were refused, which were stored, which were then deleted) reads deleted data as live and cannot distinguish "refused" from "deleted".
Fix: same state mutation as Cause 1, in the BatchDeleteGeofence handler.
Traces: location-geofence-batch-entry-refusals#task#7.

Cause 3 of 3: a multi-geofence BatchPutGeofence followed by a BatchDeleteGeofence of both ids still lists both.
AWS: same operations as Cause 1. BatchDeleteGeofence accepts up to 10 ids per call (Smithy: GeofenceIds @length 1..10) and removes all of them, so the follow-up ListGeofences is 200 with Entries == [].
Emulator: 200 with both geofence entries still present; the replay polled 10 times and the list stayed at 2 items instead of 0.
Why: the delete is silently a no-op for the whole batch, not just for one id, so a client that deletes a collection's contents and then lists it is told nothing was removed.
Fix: same state mutation as Cause 1 — the handler must purge every requested id, not a subset.
Traces: location-geofence-batch-put-and-batch-delete#task#5.

## Evidence
Cause 1 — location-geofence-batch-delete-reports-unknown-id#task#4 (ListGeofences): status 200 on both sides, but $.Entries was expected [] and the emulator returned 1 item; $.Entries[0] expected absent, got the full stored geofence record (GeofenceId/Geometry.Circle/Status ACTIVE/CreateTime/UpdateTime). The replay's poll gave up after 21 attempts with the cap at 60s, i.e. the list never drained.
Cause 2 — location-geofence-batch-entry-refusals#task#7 (ListGeofences): status 200 on both sides, $.Entries[0] expected absent, got the geofence stored by the batch put's one valid counter-clockwise polygon entry (Status ACTIVE, CreateTime/UpdateTime present).
Cause 3 — location-geofence-batch-put-and-batch-delete#task#5 (ListGeofences): status 200 on both sides, $.Entries expected [] and got 2 items; $.Entries[0] and $.Entries[1] both expected absent, each returned as a full polygon geofence record. Poll: 2 item(s), not 0, after 10 attempts.
Static corroboration in the checkout: services/service-com-amazonaws-location-locationservice/src/ops/batch_delete_geofence.rs lines 4-12 still carry the '//! SCAFFOLDED, NOT IMPLEMENTED:' marker and the handler returns crate::scaffolded::Scaffolded::not_implemented (HTTP 501); services/service-com-amazonaws-location-locationservice/src/ops/list_geofences.rs lines 3-13 document the operation as IMPLEMENTED, reading crate::state::GeofenceCollection::geofences, which is why the stale rows come from the store and not from the listing projection.
Note: the geofence ids, polygon/circle coordinates and the CreateTime/UpdateTime values above are this run's fixture values, not requirements — the requirement is that a geofence removed by BatchDeleteGeofence no longer appears in ListGeofences' Entries and that Entries is an empty list once the collection is drained.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay location-geofence-batch-delete-reports-unknown-id, location-geofence-batch-entry-refusals and location-geofence-batch-put-and-batch-delete.
2. Cause 1: CreateGeofenceCollection, BatchPutGeofence one valid geofence, then BatchDeleteGeofence(CollectionName=<collection>, GeofenceIds=[<that id>, <an id the collection does not hold>]). Expect 200 with Errors naming only the unknown id, then ListGeofences(<collection>) => 200 with Entries == [].
3. Cause 2: CreateGeofenceCollection, BatchPutGeofence with a mix of invalid entries and one valid counter-clockwise exterior-ring polygon, then BatchDeleteGeofence of the accepted id, then ListGeofences(<collection>) => 200 with Entries == [].
4. Cause 3: CreateGeofenceCollection, BatchPutGeofence two valid geofences, BatchDeleteGeofence with both ids, then ListGeofences(<collection>) => 200 with Entries == [].
5. Observe instead that each BatchDeleteGeofence answers 501 NotImplemented and every ListGeofences afterwards answers 200 still enumerating the geofences, never draining within the replay's polling window.
