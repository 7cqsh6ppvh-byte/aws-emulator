Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 106578032ca36eb42cecd376837306e21cce8a8f

# Rejecting a newer revision withdraws the last approved revision from the discovery surface, so the record disappears from all three discovery reads

_Filed: 2026-12-04T20:17:47Z_
_Operation: ListDiscoverableRegistryRecords | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `106578032ca36eb42cecd376837306e21cce8a8f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This model states that turning down a newer revision does NOT take the previously approved content off the discovery surface. The discovery projection in this crate is built exactly on that rule — it serves the record's APPROVED REVISION and reports `status: APPROVED` for it whatever the record's live status is (which is why an EDITED record, whose live status is DRAFT, is still listed). But the published revision the projection reads is dropped the moment a curator rejects the record, so the approve -> edit -> submit -> reject path makes the record vanish from ListDiscoverableRegistryRecords, SearchDiscoverableRegistryRecords and BatchGetDiscoverableRegistryRecord (the batch read then reports it as a RESOURCE_NOT_FOUND per-record error), instead of continuing to serve the last approved revision.

Note the asymmetry this leaves inside the crate's own stated rule: an edit that is never reviewed keeps the last approved revision discoverable (the projection's and the owner's docs both say so), while an edit that is reviewed and TURNED DOWN silently destroys it — the opposite of what the model says a rejection does. DEPRECATED is a different case the model does settle the other way ("A DEPRECATED record isn't discoverable"), so only the REJECTED arm is at issue.

## Evidence

Smithy (this service's model), `RegistryRecordStatus` doc — smithy_query(query="doc", shape="RegistryRecordStatus"): "A record is DRAFT before it is submitted, PENDING_APPROVAL while it awaits curator review, and APPROVED after it is approved and discoverable. **Rejecting a newer revision keeps the last approved revision discoverable.** A DEPRECATED record isn't discoverable."

The projection every discovery read of this crate goes through serves the published revision and ignores the record's live status — services/service-com-amazonaws-agentregistry-agentregistry/src/state/owner.rs:158 and :176-181:
```
let published = held.approved_revision.as_ref();
...
// A published revision IS approved content, so that is the status a discovery read
// reports for it; the record's live status is the control plane's to report.
status: match published {
    Some(_) => super::STATUS_APPROVED.to_string(),
    None => held.status.clone(),
},
```
and owner.rs:141-149 states the intent: "a record that has one is projected from it, whatever content the control plane holds for the record now and whatever status the record is in there: an edit withdraws the record from the approval workflow without publishing the edited content, so consumers keep resolving the last approved revision until that edit is approved in turn".

The published revision the projection reads is destroyed on REJECTED — services/service-com-amazonaws-agentregistrycontrol-agentregistrycontrol/src/state.rs:671:
```
RECORD_REJECTED | RECORD_DEPRECATED => self.approved_revision = None,
```
which contradicts the sentence written three hundred lines above it, state.rs:317-319: "The approved revision a withdrawn record had published stays published until the edit is approved in turn ([`RegistryRecord::settle_at_status`])." — after a rejection it does not stay published at all.

Test coverage: services/service-com-amazonaws-agentregistry-agentregistry/tests/all/owner_store_is_the_discovery_surface.rs:445 pins only the case with NO newer revision — `("a rejected record", Workflow::Rejected, "REJECTED", false)`, whose row comment is "Submitted, then turned down by the curation workflow" — so the "rejecting a NEWER revision" case the model's sentence is about is covered by no row of this suite.

## Steps to Reproduce

1. Through the control plane, create a registry and a record in it, and get the record to APPROVED (submit it to an auto-approving registry), so a revision is published.
2. Confirm the record is served by ListDiscoverableRegistryRecords / SearchDiscoverableRegistryRecords / BatchGetDiscoverableRegistryRecord.
3. Call UpdateRegistryRecord to edit the record's content: the record settles at DRAFT, and the discovery reads still serve the LAST APPROVED revision (the crate's stated rule).
4. Submit the edited record for approval in a registry that does not auto-approve, so it settles at PENDING_APPROVAL.
5. Call UpdateRegistryRecordStatus with status REJECTED (an allowed transition from PENDING_APPROVAL).
6. Call ListDiscoverableRegistryRecords for the registry: the record is absent. Expected per `RegistryRecordStatus` ("Rejecting a newer revision keeps the last approved revision discoverable"): the record is still listed, serving the last approved revision with status APPROVED. BatchGetDiscoverableRegistryRecord for the same record likewise reports a RESOURCE_NOT_FOUND entry instead of the approved revision.
