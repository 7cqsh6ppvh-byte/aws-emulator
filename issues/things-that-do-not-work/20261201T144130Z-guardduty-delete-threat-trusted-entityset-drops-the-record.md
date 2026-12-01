Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: guardduty.threatentityset-lifecycle guardduty.trustedentityset-lifecycle-create-delete
Issue-Shape-Id: com.amazonaws.guardduty#GuardDutyAPIService
Issue-Key: guardduty|GetThreatEntitySet|ResourceNotFoundException
Issue-Key: guardduty.trustedentityset-lifecycle-create-delete|run#13|AssertionError|assert result in ("DELETE_PENDING", "DELETED", "BadRequestException"), (
Issue-Commit: 6ab462a9ceb642c68ff1bf182e071e01a21fe345

# guardduty: Delete{Threat,Trusted}EntitySet drops the record outright, so the post-delete read is refused 404 ResourceNotFoundException instead of reporting DELETE_PENDING/DELETED (and the absence class is unmodeled)

> _Note: this issue was identified against the code base at commit `6ab462a9ceb642c68ff1bf182e071e01a21fe345`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetThreatEntitySet

## Description
REOPENS 20261121T203406Z-guardduty-entity-set-deletion-is-unobservable-get-threat.md: its fix left the call refused. The post-delete GetThreatEntitySet / GetTrustedEntitySet read is still refused where the recording answers 200, and the refusal still carries the same unmodeled class; the handler/state code in the checkout today has the pre-fix shape again (both Get handlers comment that "The record a delete took away is GONE from the store", and both Delete handlers comment that the removal is "COMPLETE" so "the id resolves to nothing"). Note the open issue 20261127T113846Z-guardduty-an-accepted-deletethreatentityset-never-completes-getthreatentityset-keeps.md describes the OPPOSITE shape (a deleted record retained forever, Get answering 200 indefinitely); the code now in the checkout does neither — it removes the record instantly — so neither that issue nor the fixed one above covers the behavior replayed here. This issue bundles 2 distinct root causes in the guardduty entity-set family (ThreatEntitySet and TrustedEntitySet share the removal helper and the absence template, so each cause shows in both). Fix BOTH before submitting.

Cause 1 of 2: Delete{Threat,Trusted}EntitySet removes the record synchronously, so Get{Threat,Trusted}EntitySet can never report the DELETE_PENDING -> DELETED progression.
AWS: Smithy ThreatEntitySetStatus and TrustedEntitySetStatus are enums with values [INACTIVE, ACTIVATING, ACTIVE, DEACTIVATING, ERROR, DELETE_PENDING, DELETED], and GetThreatEntitySet/GetTrustedEntitySet both declare Status as a required output member — the two delete states exist because the delete is asynchronous and observable through the read. Recorded behavior: after a successful Delete*, Get* on the SAME id keeps answering HTTP 200 and reports Status DELETE_PENDING while removal is in flight, then DELETED when it finishes; only once the record is finally gone is the id refused with the family's absence refusal (see cause 2). The recorded checks encode exactly that: one polls GetThreatEntitySet until Status == DELETED and treats any error from that read as a failure; its TrustedEntitySet sibling accepts DELETE_PENDING, DELETED, or the family's 400 absence code.
Emulator: the delete takes the set off the detector and the record is dropped, so the very next read falls into the absence branch and is refused — DELETE_PENDING and DELETED are states no entity set on this emulator can ever be observed in.
Why: a client that deletes an entity set and waits for the documented DELETE_PENDING -> DELETED transition (teardown code, reconcilers, retry loops) takes an exception out of its poll loop instead of a terminal status, and cannot distinguish "delete accepted, still pending" from "this id never existed".
Fix: the shared entity-set removal in this crate's state, reached from the DeleteThreatEntitySet and DeleteTrustedEntitySet handlers, must RETAIN the record, stamp it DELETE_PENDING at acceptance and let the state clock settle it to DELETED for a bounded window; the absence branch of the two Get handlers must be reached only after that retained record is finally gone.
Traces: guardduty.threatentityset-lifecycle, guardduty.trustedentityset-lifecycle-create-delete.

Cause 2 of 2: the entity-set absence refusal is an UNMODELED ResourceNotFoundException under HTTP 404 instead of BadRequestException under HTTP 400.
AWS: Smithy GetThreatEntitySet and GetTrustedEntitySet each declare exactly two errors — BadRequestException (errorKind client, httpError 400, members message/type) and InternalServerErrorException (errorKind server, httpError 500); the Delete* twins declare the same two. ResourceNotFoundException (httpError 404) is modeled by the service but appears in neither operation's error list, so AWS cannot answer these calls with it. Recorded behavior: an entity-set id the detector holds no record for (never minted, minted under another detector, or already fully removed) is refused with HTTP 400 and error code BadRequestException — the recorded check names that as the tolerated "already gone" outcome and its assertion accepts the code BadRequestException. The requirement is the 400/BadRequestException pair carrying GuardDuty's fixed absence sentence for this family, which interpolates nothing from the request (no member name, no id value); the id or name from any one run is never part of it.
Emulator: HTTP 404 with error code ResourceNotFoundException and the message 'The specified entity set does not exist.' (entirely fixed text, no request/state values), emitted from the absence branch of both Get handlers and both Delete handlers.
Why: an SDK derives its typed error classes from the model, so a caller catching BadRequestException — the only client-error class these operations model — does not catch the emulator's ResourceNotFoundException; except/catch blocks written against AWS fall through and crash, retry classification is wrong, and the status a client branches on is 404 where AWS gives 400.
Fix: the absence branch of the GetThreatEntitySet, GetTrustedEntitySet, DeleteThreatEntitySet and DeleteTrustedEntitySet handlers (and the shared absence helper they call in state) must construct the modeled BadRequestException at HTTP 400 carrying the family's fixed absence sentence, instead of the 404/ResourceNotFoundException channel.
Traces: guardduty.trustedentityset-lifecycle-create-delete, guardduty.threatentityset-lifecycle.

Source citations for both causes: services/service-com-amazonaws-guardduty-guarddutyapiservice/src/ops/get_threat_entity_set.rs lines 202-219 and src/ops/get_trusted_entity_set.rs lines 199-216 (record absent after delete; absence answered as 404 ResourceNotFoundException via crate::state::entity_set_not_found), src/ops/delete_threat_entity_set.rs lines 194-236 and src/ops/delete_trusted_entity_set.rs lines 194-236 (removal is complete at acceptance; a repeat delete refused with the same 404 class).

## Evidence
Check guardduty.threatentityset-lifecycle (verdict: error): CreateThreatEntitySet(DetectorId, Name, Format='TXT', Location=<s3 list URL>, Activate=True) returned a ThreatEntitySetId, GetThreatEntitySet reached ACTIVE, UpdateThreatEntitySet(Name=<new name>) and DeleteThreatEntitySet were accepted, and the post-delete poll for Status == 'DELETED' raised 'botocore.errorfactory.ResourceNotFoundException: An error occurred (ResourceNotFoundException) when calling the GetThreatEntitySet operation: The specified entity set does not exist.' The check has no tolerance for an error from that read, so the terminal DELETED status is unreachable.

Check guardduty.trustedentityset-lifecycle-create-delete (verdict: mismatch): CreateTrustedEntitySet -> GetTrustedEntitySet succeeded (Name matched, Status ACTIVATING/ACTIVE), DeleteTrustedEntitySet returned 200, and the post-delete read produced 'AssertionError: expected DELETE_PENDING/DELETED status or BadRequestException after delete, got ResourceNotFoundException'. This pins the failure to the read AFTER the delete and shows both causes at once.

Expected (recorded): post-delete Get{Threat,Trusted}EntitySet -> HTTP 200 with Status DELETE_PENDING, then DELETED; once the record is gone, HTTP 400 with error code BadRequestException and the family's fixed absence sentence.
Actual (emulator): post-delete Get{Threat,Trusted}EntitySet -> HTTP 404, error code ResourceNotFoundException, message 'The specified entity set does not exist.' (fixed text; nothing interpolated), immediately and forever.

Smithy grounding (services/service-com-amazonaws-guardduty-guarddutyapiservice/smithy-model/com-amazonaws-guardduty-guarddutyapiservice.json): GetThreatEntitySet errors = [BadRequestException (client, 400), InternalServerErrorException (server, 500)]; GetTrustedEntitySet, DeleteThreatEntitySet, DeleteTrustedEntitySet = the same two; ThreatEntitySetStatus = TrustedEntitySetStatus = [INACTIVE, ACTIVATING, ACTIVE, DEACTIVATING, ERROR, DELETE_PENDING, DELETED]; GetThreatEntitySet.Status and GetTrustedEntitySet.Status are required output members; ResourceNotFoundException is a service shape with httpError 404 bound to neither operation.

## Steps to Reproduce
1. guardduty CreateDetector(Enable=true) (or adopt the region's detector).
2. Put a TXT list object in an S3 bucket, e.g. body '198.51.100.42\n', key 'list.txt'.
3. CreateTrustedEntitySet(DetectorId, Name=<unique>, Format='TXT', Location='s3://<bucket>/list.txt', Activate=true) -> note TrustedEntitySetId.
4. GetTrustedEntitySet(DetectorId, TrustedEntitySetId) -> 200, Status ACTIVATING/ACTIVE.
5. DeleteTrustedEntitySet(DetectorId, TrustedEntitySetId) -> 200.
6. Poll GetTrustedEntitySet for the same id. Expect HTTP 200 with Status DELETE_PENDING and then DELETED, and only after the record is finally gone HTTP 400 BadRequestException with the family's fixed absence sentence; observe HTTP 404 ResourceNotFoundException 'The specified entity set does not exist.' on the first poll.
7. Repeat steps 3-6 with CreateThreatEntitySet/GetThreatEntitySet/DeleteThreatEntitySet (check guardduty.threatentityset-lifecycle also renames via UpdateThreatEntitySet first) — identical outcome.
8. Cause 2 in isolation: GetTrustedEntitySet (or GetThreatEntitySet, or a second Delete*) with a well-formed id no create ever minted under the detector. Expect HTTP 400 BadRequestException; observe HTTP 404 ResourceNotFoundException, a class neither operation models.
