Issue-Source: trace-sweep-divergence
Issue-Trace: guardduty-all-set-types-coexist-on-detector
Issue-Step: task#19
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: guardduty-all-set-types-coexist-on-detector guardduty-threatentityset-lifecycle-with-metadata guardduty-trusted-entity-set-lifecycle guardduty-trustedentityset-lifecycle-with-metadata
Issue-Shape-Id: com.amazonaws.guardduty#GuardDutyAPIService
Issue-Key: guardduty|GetThreatEntitySet|4xx->2xx|$.__type
Issue-Key: guardduty|GetThreatEntitySet|4xx->2xx|$.message
Issue-Key: guardduty|GetThreatEntitySet|4xx->2xx|$.type
Issue-Key: guardduty|GetThreatEntitySet|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: guardduty|GetThreatEntitySet|4xx->2xx|status
Issue-Key: guardduty|GetTrustedEntitySet|4xx->2xx|$.__type
Issue-Key: guardduty|GetTrustedEntitySet|4xx->2xx|$.message
Issue-Key: guardduty|GetTrustedEntitySet|4xx->2xx|$.type
Issue-Key: guardduty|GetTrustedEntitySet|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: guardduty|GetTrustedEntitySet|4xx->2xx|status
Issue-Commit: 63616bac8ccec973c1941c09d55e507e699ff364

# guardduty: Get*EntitySet returns 200 with a stale body for a deleted entity set instead of 404 ResourceNotFoundException

> _Note: this issue was identified against the code base at commit `63616bac8ccec973c1941c09d55e507e699ff364`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetThreatEntitySet

## Description
The emulator's GuardDuty entity-set read operations do not fail for an entity-set id that no longer exists (or never existed) on the detector: after the set is deleted, the read still answers 200 with a set body instead of the modeled not-found error. Two read operations share this one fault — the lookup in the entity-set state/handler treats a missing id as a hit rather than raising the not-found error path — so both must be fixed and both must be re-replayed. 2 causes.

Cause 1 of 2: GetThreatEntitySet on a deleted/unknown ThreatEntitySetId.
  AWS: Smithy GetThreatEntitySet — GET /detector/{DetectorId}/threatentityset/{ThreatEntitySetId}, success code 200; the on-disk model binds only BadRequestException (400) and InternalServerErrorException (500), so for the not-found case this is recorded behavior only. The recording shows AWS answering HTTP 404 with error code ResourceNotFoundException (carried in the body as both `__type` and `type`, and in the response header `x-amzn-errortype`) and message `The specified entity set does not exist.` — that message is entirely fixed text for this error class, with no variable parts interpolated from the request or state (the detector id and entity-set id do not appear in it).
  Emulator: answers HTTP 200 and a GetThreatEntitySet success body; none of `$.message`, `$.__type`, `$.type` or header `x-amzn-errortype` is present.
  Why: a client cannot tell a deleted entity set from a live one. Delete-then-read confirmation loops, idempotent cleanup code and SDK error handling that catches ResourceNotFoundException all see success, so callers keep operating on, re-deleting, or reporting a threat entity set that no longer exists, and nothing surfaces the removal.
  Fix: the GetThreatEntitySet handler and the entity-set lookup in GuardDuty detector state — resolve the id against the detector's stored threat entity sets and, on a miss, return the ResourceNotFoundException error path (404, errortype header, `__type`/`type`, fixed message) rather than falling through to the success serializer.
  Traces: guardduty-all-set-types-coexist-on-detector#task#19 (representative); also guardduty-threatentityset-lifecycle-with-metadata#task#6.

Cause 2 of 2: GetTrustedEntitySet on a deleted/unknown TrustedEntitySetId.
  AWS: Smithy GetTrustedEntitySet — GET /detector/{DetectorId}/trustedentityset/{TrustedEntitySetId}, success code 200; model binds only BadRequestException (400) and InternalServerErrorException (500), so the not-found case is recorded behavior only. The recording shows HTTP 404, error code ResourceNotFoundException (body `__type` and `type`, header `x-amzn-errortype`), message `The specified entity set does not exist.` — fixed text, no request- or state-derived parts.
  Emulator: answers HTTP 200 with a GetTrustedEntitySet success body and no error fields or errortype header.
  Why: same class of breakage on the trusted-list side — deleted trusted entity sets still read back as present, so allow-list state reported to a client diverges from the detector's real configuration and cleanup/verification logic silently passes.
  Fix: the GetTrustedEntitySet handler and the same entity-set lookup in GuardDuty detector state; both read paths should share one not-found error path.
  Traces: guardduty-all-set-types-coexist-on-detector#task#21 (representative); also guardduty-trusted-entity-set-lifecycle#task#6, guardduty-trustedentityset-lifecycle-with-metadata#task#6.

Note: the only other guardduty divergence in this sweep (GetInvestigation summary text) is already owned by open issue 20261201T043114Z-guardduty-getinvestigation-serves-an-emulator-authored-investigation-summary--r2.md and is not part of this bundle.

## Evidence
Cause 1 — GetThreatEntitySet, fixture guardduty-all-set-types-coexist-on-detector step task#19 (cluster of 2):
  Expected: status 404; $.__type = 'ResourceNotFoundException'; $.type = 'ResourceNotFoundException'; header x-amzn-errortype = 'ResourceNotFoundException'; $.message = 'The specified entity set does not exist.'
  Actual:   status 200; $.message, $.__type, $.type and header x-amzn-errortype all missing (success body served instead).
  Other cluster member: guardduty-threatentityset-lifecycle-with-metadata#task#6.

Cause 2 — GetTrustedEntitySet, fixture guardduty-all-set-types-coexist-on-detector step task#21 (cluster of 3):
  Expected: status 404; $.__type = 'ResourceNotFoundException'; $.type = 'ResourceNotFoundException'; header x-amzn-errortype = 'ResourceNotFoundException'; $.message = 'The specified entity set does not exist.'
  Actual:   status 200; $.message, $.__type, $.type and header x-amzn-errortype all missing.
  Other cluster members: guardduty-trusted-entity-set-lifecycle#task#6, guardduty-trustedentityset-lifecycle-with-metadata#task#6.

Model evidence: Smithy GetThreatEntitySet / GetTrustedEntitySet bind GET /detector/{DetectorId}/threatentityset|trustedentityset/{id} with success code 200 and declare only BadRequestException (400) and InternalServerErrorException (500); the 404 ResourceNotFoundException shape and its fixed message text come from the recordings.

## Steps to Reproduce
1. Replay the wire corpus against the emulator: replay_wire_corpus().
2. Cause 1: fixture guardduty-all-set-types-coexist-on-detector, step task#19 — create a detector, create a threat entity set, delete it (or use any unknown ThreatEntitySetId), then call GetThreatEntitySet on that detector/id. The emulator answers 200 with a set body; AWS answers 404 ResourceNotFoundException with message 'The specified entity set does not exist.' Same via guardduty-threatentityset-lifecycle-with-metadata#task#6.
3. Cause 2: fixture guardduty-all-set-types-coexist-on-detector, step task#21 — same sequence with CreateTrustedEntitySet/DeleteTrustedEntitySet, then GetTrustedEntitySet on the deleted id. The emulator answers 200; AWS answers 404 ResourceNotFoundException with the same message. Also reproducible via guardduty-trusted-entity-set-lifecycle#task#6 and guardduty-trustedentityset-lifecycle-with-metadata#task#6.
4. After fixing, re-replay both representative steps (task#19 and task#21) plus the other cluster members listed above.
