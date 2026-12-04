Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 3bdee7f07b6888d02be11d55c308ee3236690b16

# A depot-token rotation changes the stored environment without moving its modifiedAt, the one write path in the crate that skips the re-stamp guard

_Filed: 2026-12-04T02:04:00Z_
_Operation: GetDepotUrl | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `3bdee7f07b6888d02be11d55c308ee3236690b16`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`GetDepotUrl` writes the environment record: it mints a depot authentication token and stores it on `StoredEnvironment::depot_token` (first call), and a call carrying `rotate` true REPLACES the stored token with a different one. That write is a mutation of the environment's own stored field — exactly the same kind of mutation `TagResource`/`UntagResource` make to `StoredEnvironment::tags` — yet the handler never dates it: `crate::state::note_modified_at` is never called in `get_depot_url.rs`, and `environment.modified_at_ms` is left wherever the last unrelated change put it.

So after a rotation, `GetEnvironment` and `ListEnvironments` report an `Environment$modifiedAt` / `EnvironmentSummary$modifiedAt` that predates the environment's current depot credential, while the identical class of change to `tags` does move the stamp. The stale stamp is not only reported: `StoredEnvironment::own_records_changed_at_ms` (state.rs:2371-2383) reads `self.modified_at_ms` and is what dates `Check$impairedSince` through `check_impaired_at_ms`, so the rotation is also invisible to that derived onset.

The handler's own module doc asserts the opposite of what the write is — it claims the call "moves no state, consumes no quota and bumps no counter" one sentence after conceding the token replacement is "the only thing it writes" — which is how the re-stamp came to be omitted. Every other mutating handler in this crate re-stamps the record it changed and guards that re-stamp on having really changed something; this one changes the record and never re-stamps at all.

The defect is the missing re-stamp on the call that really replaced the stored token (rotate true, and the first call that issues one). An idempotent non-rotating repeat changes nothing and must keep leaving the stamp alone, exactly as `TagResource`'s no-op merge does.

## Evidence

MODEL (the field the stamp feeds):
- `smithy_query(query="doc", shape="Environment", member="modifiedAt")` -> "The date and time that the environment was modified."

THE WRITE, UNDATED — services/service-com-amazonaws-evs-amazonelasticvmwareservice/src/ops/get_depot_url.rs:220-235:
```
            None => {
                let minted = crate::state::mint_depot_token(ctx.credential_store())
                    ...
                // Stored, so the next call reports this token rather than a fresh one,
                // and so a rotation revokes the token it replaced.
                environment.depot_token = Some(minted.clone());
                minted
            }
```
(`note_modified_at` appears nowhere in this file.)

THE HANDLER'S OWN CLAIM — get_depot_url.rs:12-15:
```
//! ... That is the only thing it writes: it moves no state, consumes no
//! quota and bumps no counter, and once a token has been issued a non-rotating call
//! leaves the store exactly as the next caller finds it.
```

THE SIBLING THAT DOES RE-STAMP THE SAME KIND OF FIELD — src/ops/tag_resource.rs:253-267:
```
        // `@idempotent`: the end state is what the call asks for, so a merge that leaves
        // the stored tag map exactly as it was modified the resource not at all. Only a
        // call that really changed a tag re-stamps the record ...
        if merged != environment.tags {
            environment.tags = merged;
            // Dated at the instant the tag was written, through the guard every record of
            // this service is re-stamped through ...
            crate::state::note_modified_at(
                &mut environment.modified_at_ms,
                crate::state::now_ms(),
            );
        }
```
and src/ops/untag_resource.rs:206-218 applies the identical guard for the keys it removes.

THE CRATE'S STATED RULE — src/state.rs:2245-2256 (`note_child_change`):
```
    /// "The date and time that the environment was modified" (`Environment$modifiedAt`):
    /// ... every accepted mutation of one
    /// is a modification of the environment itself, whichever direction it goes in ...
    /// A call that changes nothing (an idempotent repeat, or a refused request) must not
    /// reach here, which is why each caller guards it on having really changed something.
    ...
    /// That is [`note_modified_at`], the
    /// guard every record of this service is re-stamped through.
```

THE FIELD THAT IS WRITTEN IS THE ENVIRONMENT'S OWN — src/state.rs:1807-1816:
```
    /// The authentication token this environment's Amazon EVS Custom Addon depot is
    /// reached with ...
    /// Held on the environment because the depot is an environment's own ...
    pub depot_token: Option<String>,
```
beside src/state.rs:1730-1731:
```
    /// Epoch milliseconds the environment was last modified at.
    pub modified_at_ms: i64,
```

DERIVED VALUE THAT READS THE STALE STAMP — src/state.rs:2371-2383 (`own_records_changed_at_ms`) chains `::std::iter::once(self.modified_at_ms)` and feeds `Self::check_impaired_at_ms` (state.rs:2395-2400), the onset of `Check$impairedSince`.

TEST COVERAGE: tests/all/depot_url.rs exercises issue/rotate/per-environment isolation and never reads `modifiedAt` (grep for `modifiedAt|modified_at` in that file returns nothing), so no test pins the current behaviour. tests/all/environment_child_change_stamps.rs:6-14 states the stamp rule for child-record mutations and tests/all/tag_resource_idempotent_stamp.rs pins the tag case; neither covers `GetDepotUrl`.

## Steps to Reproduce

1. Create an environment with CreateEnvironment and let it settle to CREATED.
2. Call GetEnvironment and record `environment.modifiedAt` (call it T0).
3. Call GetDepotUrl with `{"environmentId": "<id>"}` (no `rotate`) and record the issued `token`.
4. Wait long enough for the wall clock to advance past T0, then call GetDepotUrl with `{"environmentId": "<id>", "rotate": true}`; observe a DIFFERENT `token` and `depotUrl` — the environment's stored depot credential has been replaced.
5. Call GetEnvironment again: `environment.modifiedAt` is still T0, unchanged by the rotation. ListEnvironments reports the same stale `modifiedAt` in the environment's summary.
6. Contrast with the identical class of change on the environment's own `tags` field: call TagResource with a new key, then GetEnvironment — `modifiedAt` has moved (tag_resource.rs:257-267).
