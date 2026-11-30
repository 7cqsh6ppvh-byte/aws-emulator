Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: medical-imaging.get-image-frame-of-deleted-image-set-rejected medical-imaging.get-image-frame-unknown-frame-id-rejected medical-imaging.get-image-frame-unknown-frame-id-not-found-rejected medical-imaging.list-datastores-maxresults-out-of-range-rejected medical-imaging.update-image-set-metadata-concurrent-conflict
Issue-Shape-Id: com.amazonaws.medicalimaging#AHIGatewayService
Issue-Key: medical-imaging.get-image-frame-of-deleted-image-set-rejected|_refusal#15|AssertionError|raise AssertionError(f"expected a refusal, but the call succeeded: {result!r}")
Issue-Key: medical-imaging.get-image-frame-unknown-frame-id-rejected|run#16|AssertionError|assert got == (
Issue-Key: medical-imaging.get-image-frame-unknown-frame-id-not-found-rejected|run#11|AssertionError|assert refused == (
Issue-Key: medical-imaging.list-datastores-maxresults-out-of-range-rejected|run#5|AssertionError|assert message == expected_message, f"expected message {expected_message!r}, got {message!r}"
Issue-Key: medical-imaging.update-image-set-metadata-concurrent-conflict|run#25|AssertionError|assert loser_code == "ConflictException", f"expected the loser to be rejected with ConflictException, got {loser_code}"
Issue-Commit: cbd76c4f67d4753494c211f79996425f9f0c72ea

# medical-imaging: 4 refusal-fidelity defects — GetImageSet serves deleted image sets, GetImageFrame's not-found message, ListDatastores maxResults ValidationException wording, and UpdateImageSetMetadata version conflict misclassified

> _Note: this issue was identified against the code base at commit `cbd76c4f67d4753494c211f79996425f9f0c72ea`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetImageSet

## Description
Four net-new root causes in the medical-imaging (AWS HealthImaging) emulator, all on refusal paths. None is covered by an open issue (the open medical-imaging issues cover SearchImageSets enum-violation wording, GetImageSetMetadata ChecksumType and the DICOM import job never settling; the two cloudformation__medical-imaging failures are OWNED and skipped).

Cause 1 of 4 — GetImageSet returns 200 for a DELETED image set instead of refusing it.
AWS: GetImageSet is modeled with ResourceNotFoundException (httpError 404) among its errors (Smithy: GetImageSet errors include ResourceNotFoundException, ConflictException, ValidationException; uri POST /datastore/{datastoreId}/imageSet/{imageSetId}/getImageSet). Recorded behavior: once DeleteImageSet has removed an image set, GetImageSet on that id is refused with HTTP 404, code ResourceNotFoundException and message "Requested ImageSet resource or its version does not exist." — that message is entirely fixed text, it carries no request- or state-derived values. The same recording shows GetImageFrame and ListImageSetVersions on the same dead id already refused with exactly that code and message by this emulator, so only GetImageSet diverges.
Emulator: answers HTTP 200 with a full GetImageSetResponse for the deleted id (imageSetState "DELETED", imageSetWorkflowStatus "DELETED", deletedAt set, imageSetArn, storageTier, etc.). The deleted tombstone row is being served as a live read instead of being treated as absent.
Why: a client cannot tell a deleted image set from a live one by calling GetImageSet; deletion-confirmation loops and "does it still exist?" guards that depend on the 404 never terminate or take the wrong branch, and code that reads versionId/state off a 200 proceeds against data AWS considers gone.
Fix: the GetImageSet handler (and whatever state lookup it shares with GetImageFrame/ListImageSetVersions, which already refuse correctly) must treat an image set in state DELETED as not found and raise ResourceNotFoundException with the message above.
Traces: medical-imaging.get-image-frame-of-deleted-image-set-rejected (the frame read, the version listing and the metadata update on the dead id all passed; only the GetImageSet read succeeded).

Cause 2 of 4 — GetImageFrame's unknown-frame ResourceNotFoundException carries the wrong message.
AWS: ResourceNotFoundException (httpError 404) is modeled on GetImageFrame. Recorded behavior: a well-formed 32-char [0-9a-z] imageFrameId the image set does not hold is refused with code ResourceNotFoundException and message "Requested ImageFrame for provided ImageSet resource does not exist." — all fixed text, no interpolated id.
Emulator: same code, but the message is "ImageFrame resource is not found."
Why: the status and code match, so clients branching on code are fine, but any client, test or log assertion that surfaces or matches the service's message text sees wording AWS never emits; message fidelity is part of the contract.
Fix: the message constant used by the GetImageFrame handler's frame lookup when the frame id is absent from the image set.
Traces: medical-imaging.get-image-frame-unknown-frame-id-rejected, medical-imaging.get-image-frame-unknown-frame-id-not-found-rejected (both also confirm the held frame is still served unchanged afterwards).

Cause 3 of 4 — ListDatastores out-of-range maxResults ValidationException message omits the offending value and member path.
AWS: Smithy: ListDatastores.maxResults @range min 1 max 50; error ValidationException (httpError 400). Recorded behavior, with client-side validation disabled so the value reaches the service: maxResults=51 is refused ValidationException with "1 validation error detected: Value '51' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 50", and maxResults=0 with "1 validation error detected: Value '0' at 'maxResults' failed to satisfy constraint: Member must have value greater than or equal to 1". The template is fixed text "<n> validation error(s) detected: Value '<value>' at '<memberPath>' failed to satisfy constraint: Member must have value less than or equal to <max>" / "... greater than or equal to <min>"; <value> comes from the request, <memberPath> is the input member, <min>/<max> are the modeled range bounds. (51/0 are this recording's values, not part of the requirement.)
Emulator: right code, truncated message — "1 validation error detected: maxResults failed to satisfy constraint: Member must have value less than or equal to 50": it drops the "Value '<value>' at '" prefix and the quoting around the member path.
Why: the standard AWS range-violation message is what tooling parses to report which member and which value was rejected; a message missing the value and the quoted member path breaks that parsing and misreports the cause to users. The same formatter is almost certainly shared by every range-constrained member in this service, so the divergence is service-wide, not specific to ListDatastores.
Fix: the shared range-constraint violation formatter used by this service's input validation (the same layer the open SearchImageSets enum-violation issue touches, which is a different violation kind).
Traces: medical-imaging.list-datastores-maxresults-out-of-range-rejected.

Cause 4 of 4 — the loser of two concurrent UpdateImageSetMetadata calls on one latestVersionId is refused ResourceNotFoundException instead of ConflictException.
AWS: Smithy: UpdateImageSetMetadata.latestVersionId is required (httpQuery "latestVersion") and the operation models both ConflictException (httpError 409) and ResourceNotFoundException (httpError 404). Recorded behavior: two in-flight updates quoting the same latestVersionId leave exactly one winner; the loser is refused with code ConflictException (optimistic-concurrency rejection on a stale version), the image set then settles imageSetWorkflowStatus UPDATED and the winner's PatientName is persisted. ResourceNotFoundException is for an absent datastore/image set/version, not for a stale-but-existing version.
Emulator: exactly one update wins (good), but the loser is refused ResourceNotFoundException — a 404 for a resource that exists.
Why: the documented retry strategy for this API is "on ConflictException, re-read the current versionId and retry the update". A 404 reads as "the image set is gone", so correct clients abort the write, log a spurious missing-resource error, or fall into delete-handling paths, and concurrent metadata updates are unusable.
Fix: the UpdateImageSetMetadata handler's version check — distinguish "image set/version does not exist" (ResourceNotFoundException) from "latestVersionId is no longer the latest" (ConflictException) in the state update that applies the metadata change.
Traces: medical-imaging.update-image-set-metadata-concurrent-conflict.

## Evidence
Cause 1 — check medical-imaging.get-image-frame-of-deleted-image-set-rejected:
  expected: GetImageSet(datastoreId, imageSetId) after DeleteImageSet -> ('ResourceNotFoundException', 'Requested ImageSet resource or its version does not exist.')
  actual:   AssertionError: expected a refusal, but the call succeeded: {'ResponseMetadata': {'HTTPStatusCode': 200, ...}, 'datastoreId': '<32-char id>', 'imageSetId': '<32-char id>', 'versionId': '1', 'imageSetState': 'DELETED', 'imageSetWorkflowStatus': 'DELETED', 'createdAt': ..., 'updatedAt': ..., 'deletedAt': ..., 'imageSetArn': 'arn:aws:medical-imaging:<region>:<account>:datastore/<id>/imageset/<id>', 'overrides': {'forced': False}, 'isPrimary': True, 'lastAccessedAt': ..., 'storageTier': 'FREQUENT_ACCESS'}
  (the preceding GetImageFrame and ListImageSetVersions on the same deleted id returned the expected ResourceNotFoundException/'Requested ImageSet resource or its version does not exist.')

Cause 2 — checks medical-imaging.get-image-frame-unknown-frame-id-rejected and .get-image-frame-unknown-frame-id-not-found-rejected:
  expected: ('ResourceNotFoundException', 'Requested ImageFrame for provided ImageSet resource does not exist.')
  actual:   ('ResourceNotFoundException', 'ImageFrame resource is not found.')

Cause 3 — check medical-imaging.list-datastores-maxresults-out-of-range-rejected (parameter_validation=False):
  expected message: "1 validation error detected: Value '51' at 'maxResults' failed to satisfy constraint: Member must have value less than or equal to 50"
  actual message:   "1 validation error detected: maxResults failed to satisfy constraint: Member must have value less than or equal to 50"
  (code ValidationException matched; the maxResults=0 case asserts the symmetric "Value '0' at 'maxResults' ... greater than or equal to 1" wording, and the in-range maxResults=10 positive control was never reached)

Cause 4 — check medical-imaging.update-image-set-metadata-concurrent-conflict:
  expected: the losing concurrent UpdateImageSetMetadata -> error code 'ConflictException' (HTTP 409)
  actual:   AssertionError: expected the loser to be rejected with ConflictException, got ResourceNotFoundException
  (exactly one winner / one loser was observed, so only the loser's classification diverges)

## Steps to Reproduce
All against the emulator's medical-imaging endpoint.

Cause 1: CreateDatastore, wait ACTIVE, import one single-frame DICOM instance via StartDICOMImportJob, find the image set with SearchImageSets. Call GetImageSet to note versionId, then DeleteImageSet. Now call GetImageSet(datastoreId, imageSetId) again — the emulator answers HTTP 200 with imageSetState 'DELETED'; AWS refuses 404 ResourceNotFoundException 'Requested ImageSet resource or its version does not exist.' Replay check medical-imaging.get-image-frame-of-deleted-image-set-rejected.

Cause 2: with the same imported image set, call GetImageFrame(datastoreId, imageSetId, imageFrameInformation={'imageFrameId': uuid4().hex}) using a well-formed 32-char id the set does not hold. The refusal's code is right but its message is 'ImageFrame resource is not found.' instead of 'Requested ImageFrame for provided ImageSet resource does not exist.'. Replay checks medical-imaging.get-image-frame-unknown-frame-id-rejected and .get-image-frame-unknown-frame-id-not-found-rejected.

Cause 3: build a medical-imaging client with botocore Config(parameter_validation=False) and call ListDatastores(maxResults=51), then ListDatastores(maxResults=0). Inspect Error.Message of each ValidationException — the 'Value '<value>' at '<member>'' prefix is missing. Replay check medical-imaging.list-datastores-maxresults-out-of-range-rejected.

Cause 4: with an imported image set, read versionId via GetImageSet, then fire two UpdateImageSetMetadata calls in parallel (ThreadPoolExecutor, 2 workers) both passing that same latestVersionId with different Patient.DICOM.PatientName values. One succeeds; read the loser's Error.Code — it is ResourceNotFoundException, not ConflictException. Replay check medical-imaging.update-image-set-metadata-concurrent-conflict.
