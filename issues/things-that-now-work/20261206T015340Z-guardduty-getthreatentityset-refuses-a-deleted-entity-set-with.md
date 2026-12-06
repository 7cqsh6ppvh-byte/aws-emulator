Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: guardduty.threatentityset-lifecycle-create-delete
Issue-Shape-Id: com.amazonaws.guardduty#GuardDutyAPIService
Issue-Key: guardduty.threatentityset-lifecycle-create-delete|run#13|AssertionError|assert code == "ResourceNotFoundException", f"expected ResourceNotFoundException after delete, got {code}"
Issue-Commit: bab850f82df7fff410692c4eec7941c9dc9e950b

# guardduty: GetThreatEntitySet refuses a deleted entity set with BadRequestException (400) instead of ResourceNotFoundException (404)

> _Note: this issue was identified against the code base at commit `bab850f82df7fff410692c4eec7941c9dc9e950b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetThreatEntitySet

## Description
One root cause.

Cause 1 of 1: the absence refusal shared by the entity-set families is wired to the wrong error shape, so a read of an entity set that no longer exists is reported as a malformed request rather than as a missing resource.

AWS: GuardDuty's entity-set reads distinguish a bad request from an absent resource. After an accepted DeleteThreatEntitySet has run its course, GetThreatEntitySet for that ThreatEntitySetId is refused with HTTP 404, error code `ResourceNotFoundException`, message `The specified entity set does not exist.` The whole message is FIXED text for this error class - it names neither the member nor the id, so there are no variable parts taken from the request or state. Smithy: `com.amazonaws.guardduty#ResourceNotFoundException` is modeled, errorKind client, httpError 404, with members Message/Type (jsonName `message`/`type`); `com.amazonaws.guardduty#BadRequestException` is errorKind client, httpError 400, documented as "A bad request exception object". GetThreatEntitySet's modeled error list is coarse (it binds only BadRequestException and InternalServerErrorException), so for the not-found code and message this is recorded behavior only: the recording shows the 404 `ResourceNotFoundException` with that message, which is the behavior the check asserts, and the service model supplies the shape, status and envelope to serialize it with.

Emulator: the same call is refused with error code `BadRequestException`. The check's post-delete poll of GetThreatEntitySet stops at the first refusal and reads its code, and it got `BadRequestException` where AWS gives `ResourceNotFoundException` (assertion: "expected ResourceNotFoundException after delete, got BadRequestException"). The accept-the-delete branch is the one exercised, i.e. DeleteThreatEntitySet was accepted and the record was later taken away correctly - only the refusal that reports its absence is wrong. The emulator's refusal is also HTTP 400, not 404, since BadRequestException carries httpError 400.

Why: a client cannot tell "this resource is gone" from "you sent me a bad request". Deletion waiters and cleanup paths that treat ResourceNotFoundException as success (and a 400/BadRequestException as a non-retryable caller bug to surface) either loop until their deadline or abort with a spurious client error; idempotent teardown helpers that swallow ResourceNotFoundException will instead propagate a failure. Retry classification also changes, because 404 and 400 are handled differently by the SDKs' error branching.

Fix: the entity-set absence refusal in the guardduty service crate's state helper (`crate::state::entity_set_not_found`, returned by the `threat_entity_sets.get(...)` miss arm of the GetThreatEntitySet handler) must construct ResourceNotFoundException with message "The specified entity set does not exist." and serialize under HTTP 404, instead of the operation's BadRequestException/400 envelope. Because the handler's doc comment says this helper is the ONE refusal both entity-set families word an unresolvable id with, the same correction applies to the sibling (trusted/threat) entity-set reads that call it, and the operation's error channel needs the ResourceNotFoundException variant available even though the operation's modeled error list does not bind it.

Traces: guardduty.threatentityset-lifecycle-create-delete. Handler: services/service-com-amazonaws-guardduty-guarddutyapiservice/src/ops/get_threat_entity_set.rs lines 205-211 (the miss arm returning `crate::state::entity_set_not_found()`), doc note at lines 6-10.

Not covered by either open guardduty issue (StartMalwareScan ResourceArn refusal; GetInvestigation Summary text) - different operation and different root cause.

## Evidence
Failing check: guardduty.threatentityset-lifecycle-create-delete [mismatch]

Replay output:
  File "check_guardduty_threatentityset_lifecycle_create_delete.py", line 67, in run
    assert code == "ResourceNotFoundException", f"expected ResourceNotFoundException after delete, got {code}"
  AssertionError: expected ResourceNotFoundException after delete, got BadRequestException

Expected (AWS, after an accepted DeleteThreatEntitySet):
  HTTP 404
  Error.Code    = ResourceNotFoundException
  Error.Message = "The specified entity set does not exist."   (entirely fixed text for this error class)

Actual (emulator):
  HTTP 400
  Error.Code    = BadRequestException

Model evidence (services/service-com-amazonaws-guardduty-guarddutyapiservice/smithy-model/com-amazonaws-guardduty-guarddutyapiservice.json):
  com.amazonaws.guardduty#ResourceNotFoundException -> errorKind client, httpError 404, members Message(jsonName message), Type(jsonName type)
  com.amazonaws.guardduty#BadRequestException       -> errorKind client, httpError 400
  GetThreatEntitySet: GET /detector/{DetectorId}/threatentityset/{ThreatEntitySetId}, success 200, modeled errors [BadRequestException 400, InternalServerErrorException 500]

Code evidence: ops/get_threat_entity_set.rs:205-211 returns crate::state::entity_set_not_found() for an id the detector holds no record for; that helper resolves to the operation's BadRequestException envelope.

## Steps to Reproduce
1. Boot the emulator and point a GuardDuty client at it.
2. detector_id = CreateDetector(Enable=true) (or reuse the account-singleton detector from ListDetectors).
3. Create an S3 object holding a newline-separated list and CreateThreatEntitySet(DetectorId=detector_id, Name=<unique>, Format="TXT", Location="s3://<bucket>/<key>", Activate=true); capture ThreatEntitySetId.
4. GetThreatEntitySet(DetectorId, ThreatEntitySetId) -> Status is ACTIVATING/ACTIVE.
5. DeleteThreatEntitySet(DetectorId, ThreatEntitySetId). (If it is refused with ConflictException while ACTIVATING, retry until accepted.)
6. Poll GetThreatEntitySet(DetectorId, ThreatEntitySetId) until it is refused, and inspect the refusal.
   Expected: HTTP 404, Error.Code ResourceNotFoundException, Error.Message "The specified entity set does not exist."
   Observed: HTTP 400, Error.Code BadRequestException.

Equivalently: run the behavioral check guardduty.threatentityset-lifecycle-create-delete.
