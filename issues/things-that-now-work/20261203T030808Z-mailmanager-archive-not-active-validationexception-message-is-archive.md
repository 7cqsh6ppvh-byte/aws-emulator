Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: mailmanager.archive-deletion-rejects-further-reads-of-its-completed-search
Issue-Shape-Id: com.amazonaws.mailmanager#MailManagerSvc
Issue-Key: mailmanager.archive-deletion-rejects-further-reads-of-its-completed-search|run#16|AssertionError|assert message == "Archive is not active.", f"unexpected message {message!r}"
Issue-Commit: 65890aa8f305c29f72f0c3f90abd10da43f8af26

# MailManager: archive-not-active ValidationException message is "Archive is not Active" instead of AWS's "Archive is not active."

> _Note: this issue was identified against the code base at commit `65890aa8f305c29f72f0c3f90abd10da43f8af26`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListArchiveSearches

## Description
Cause 1 of 1: the fixed text of the archive-not-ACTIVE refusal carried by ValidationException is misspelled relative to AWS (wrong letter case on "active", missing the terminal period), so a client that matches on the refusal text does not recognise it.

Failing check ids: mailmanager.archive-deletion-rejects-further-reads-of-its-completed-search

AWS: Smithy (services/service-com-amazonaws-mailmanager-mailmanagersvc/smithy-model/com-amazonaws-mailmanager-mailmanagersvc.json) models ListArchiveSearches with ValidationException (@httpError 400) — "The request validation has failed. For details, see the accompanying error message" — and ArchiveId (@length 3..66, @pattern ^a-[\w]{1,64}$). The model does not spell the message text, so this is recorded behavior only: after DeleteArchive puts the archive into PENDING_DELETION, an archive-scoped job read of that archive is refused with HTTP 400, Error.Code "ValidationException" and Error.Message exactly "Archive is not active." — the whole message is FIXED text; it contains no value from the request or from state (it names neither the ArchiveId nor the archive's state). The sibling refusal in the same recording, GetArchiveSearch on a search whose archive is gone, is "Search not found." and the emulator already matches that one, which confirms the recorded shape of these refusals is a single fixed sentence terminated by a period.

Emulator: the same call answers ValidationException with Error.Message "Archive is not Active" — capital "A" on "Active" and no terminal period. Status (400) and error code (ValidationException) are correct; only the message text diverges. The text is a single shared constant, so every archive-scoped operation that refuses a non-ACTIVE archive (archive searches and archive exports, i.e. the ArchiveJobRefusal::NotActive arm) emits the same wrong wording, not just ListArchiveSearches.

Why: a client that distinguishes "archive is being deleted" from other validation failures must read Error.Message, because the code is the generic ValidationException for every validation refusal of this API. Any equality or contains match on the documented sentence (retry/abort logic, test fixtures, log classifiers, CLI-driven scripts) fails against the emulator while succeeding against AWS, and the divergence is silent — the call is refused with the right code, so nothing else signals the mismatch.

Fix: the shared archive-job refusal message constant used by the ValidationException arm of the archive-scoped operations' handlers (the ArchiveJobRefusal::NotActive branch), so every operation reporting that refusal picks up the corrected text. It must read "Archive is not active." verbatim, with no interpolated id or state.

Traces: mailmanager.archive-deletion-rejects-further-reads-of-its-completed-search — the ListArchiveSearches call after DeleteArchive asserts message == "Archive is not active." and reads 'Archive is not Active'. Code citations: services/service-com-amazonaws-mailmanager-mailmanagersvc/src/state.rs:165 defines ARCHIVE_NOT_ACTIVE = "Archive is not Active"; services/service-com-amazonaws-mailmanager-mailmanagersvc/src/ops/list_archive_searches.rs:200-205 returns it for ArchiveJobRefusal::NotActive.

## Evidence
Expected (AWS, recorded): ListArchiveSearches(ArchiveId=<archive deleted moments earlier>) -> HTTP 400, Error.Code "ValidationException", Error.Message "Archive is not active." (entire message is fixed text).
Actual (emulator): HTTP 400, Error.Code "ValidationException", Error.Message "Archive is not Active" (case of "active" wrong, terminal period missing).
Replay output: AssertionError: unexpected message 'Archive is not Active' raised at check_mailmanager_archive_deletion_rejects_further_reads_of_its_completed_search.py line 69, from `assert message == "Archive is not active."`.
The same check's earlier assertion on GetArchiveSearch ("Search not found.") passed, so the archive-state refusal text is the only divergence in the check.

## Steps to Reproduce
1. mailmanager.create_archive(ArchiveName=<unique>) -> ArchiveId.
2. mailmanager.start_archive_search(ArchiveId=<id>, FromTimestamp=now-1d, ToTimestamp=now, MaxResults=10) and poll get_archive_search until Status.State == COMPLETED (positive control: the search is readable).
3. mailmanager.delete_archive(ArchiveId=<id>).
4. mailmanager.list_archive_searches(ArchiveId=<id>) and read the ClientError's Error.Code and Error.Message.
   Expected: ValidationException / "Archive is not active."  Actual: ValidationException / "Archive is not Active".
