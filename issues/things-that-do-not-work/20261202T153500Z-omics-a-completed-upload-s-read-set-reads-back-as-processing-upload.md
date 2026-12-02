Issue-Source: fixer-followup
Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: omics.complete-multipart-read-set-upload-mismatched-parts-rejected
Issue-Shape-Id: com.amazonaws.omics#Omics
Issue-Key: omics.complete-multipart-read-set-upload-mismatched-parts-rejected|run#27|AssertionError|assert meta["status"] == "ACTIVE", f"the completed read set is {meta['status']!r}: {meta.get('statusMessage')!r}"
Issue-Commit: 38149a344af543dc8776e09827baf7d5f58ac5a1

# omics: the read set a completed upload forms is read back as PROCESSING_UPLOAD where the recorded service already reports ACTIVE

> _Note: this issue was filed by the fixer of `20261127T141502Z-omics-7-net-new-root-causes-read-set.md`, which closed that issue's seven read-set and run causes; this is the step the same recorded check fails on once those are fixed. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetReadSetMetadata

## Description
Cause 1 of 1: a `GetReadSetMetadata` taken straight after `CompleteMultipartReadSetUpload` reports the read set's `status` as `PROCESSING_UPLOAD`, where the recorded service already reports `ACTIVE`.

AWS: `CompleteMultipartReadSetUpload` answers the read set's id, and the recorded check then reads the read set's metadata and requires `status` `ACTIVE` (Smithy: `GetReadSetMetadata.status` -> `ReadSetStatus` = ARCHIVED | ACTIVATING | ACTIVE | DELETING | DELETED | PROCESSING_UPLOAD | UPLOAD_FAILED).

Emulator: the completion inserts the read set with `crate::state::READ_SET_STATUS_PROCESSING_UPLOAD` and owes the move to `READ_SET_STATUS_ACTIVE` to the clock, `crate::state::TRANSITION_DELAY` later, so a read taken immediately after the completion sees the transient status. That span is this emulator's own chosen one, not a duration AWS publishes.

Why: a client that completes an upload and reads the read set back in the same breath — the ordinary direct-upload sequence — sees a status the recorded service does not report at that point, and a caller that treats `PROCESSING_UPLOAD` as "not usable yet" waits where AWS does not.

Fix: decide, for the read set a completion forms, whether a status transition is owed at all. Weigh the emulator's rule that a resource reported in a non-terminal status must be observably transient (which this crate's own suites assert — a data read of a `PROCESSING_UPLOAD` read set is refused with the modelled conflict) against the recorded read. If the recorded service is right that the read set is readable as `ACTIVE` by the time the completion's caller can ask, the completion should insert it `ACTIVE` (and the data-plane conflict rule and the suites that pin it have to move with that); if the transient status stays, this issue should be closed as not-a-real-issue with the recording cited. Either way the change belongs to the completion handler (`src/ops/complete_multipart_read_set_upload.rs`, where the status and `status_due_at_ms` are set) and `crate::state` (`READ_SET_STATUS_PROCESSING_UPLOAD`, `TRANSITION_DELAY`), not to the metadata reader, which reports what the record holds.

Traces: `omics.complete-multipart-read-set-upload-mismatched-parts-rejected` step `run#27`. Emulator source: `services/service-com-amazonaws-omics-omics/src/ops/complete_multipart_read_set_upload.rs` (the read set inserted with the transient status and a due instant) and `services/service-com-amazonaws-omics-omics/src/state.rs` (`READ_SET_STATUS_PROCESSING_UPLOAD`, `READ_SET_STATUS_ACTIVE`, `TRANSITION_DELAY`).

## Evidence
Behavioral suite `simparity-behavioral-aws-v1`, check `omics.complete-multipart-read-set-upload-mismatched-parts-rejected`: after the refusals it asserts (which the parent issue's fix closed), the check completes the upload with the parts the upload holds and reads the read set's metadata, asserting `status == "ACTIVE"`. Observed at replay: `the completed read set is 'PROCESSING_UPLOAD': None`.

## Steps to Reproduce
1. Boot the emulator and point an omics client at it.
2. `CreateSequenceStore`, then `CreateMultipartReadSetUpload(sourceFileType=FASTQ, subjectId, sampleId, name)`.
3. `UploadReadSetPart(partSource=SOURCE1, partNumber=1, payload=<gzipped FASTQ>)`, keep the checksum.
4. `CompleteMultipartReadSetUpload` with that part, then immediately `GetReadSetMetadata` on the returned `readSetId`.
5. Observe `status` `PROCESSING_UPLOAD` where the recording reports `ACTIVE` (the emulator reaches `ACTIVE` one transition span later).
