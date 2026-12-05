Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: glue.glossary-term-create-missing-glossary-rejected glue.glossary-term-missing-glossary-rejected glue.glossary-term-update-nonexistent-rejected glue.put-data-catalog-export-configuration-conflict-rejected
Issue-Shape-Id: com.amazonaws.glue#AWSGlue
Issue-Key: glue.glossary-term-create-missing-glossary-rejected|run#5|AssertionError|assert code == "EntityNotFoundException", (
Issue-Key: glue.glossary-term-missing-glossary-rejected|run#4|AssertionError|assert code == "EntityNotFoundException", f"expected EntityNotFoundException, got {code!r}"
Issue-Key: glue.glossary-term-update-nonexistent-rejected|run#4|AssertionError|assert code == "EntityNotFoundException", code
Issue-Key: glue.put-data-catalog-export-configuration-conflict-rejected|_error_code#9|AssertionError|raise AssertionError(f"expected the call to be rejected, but it succeeded with {result!r}")
Issue-Commit: c9ef1d624cb56ec410e1e96f51aa7d05ee57e6e9

# glue: 2 net-new causes — glossary identifier constraint rejection masks EntityNotFoundException, and PutDataCatalogExportConfiguration accepts an incompatible encryption switch

> _Note: this issue was identified against the code base at commit `c9ef1d624cb56ec410e1e96f51aa7d05ee57e6e9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateGlossaryTerm, UpdateGlossaryTerm, PutDataCatalogExportConfiguration

## Description
This bundle carries 2 net-new root causes, both in glue, both on refusal paths: one turns a missing-entity refusal into an unmodeled validation refusal, the other fails to refuse at all. A fixer must close BOTH causes before submitting.

Cause 1 of 2: a glossary/glossary-term identifier that does not satisfy the modeled GlossaryId / GlossaryTermId pattern is refused with ValidationException by the request walk, so the operation's own EntityNotFoundException for an identifier that resolves to nothing is never reached.
AWS: Smithy models CreateGlossaryTermRequest.GlossaryIdentifier -> GlossaryId, @required, @length 1..36, @pattern ^[a-z0-9]+$; UpdateGlossaryTermRequest.Identifier -> GlossaryTermId with the same constraints; GetGlossaryRequest.Identifier -> GlossaryId likewise. The error sets these three operations bind are AccessDeniedException, AlreadyExistsException, ConcurrentModificationException, EntityNotFoundException, InternalServiceException, InvalidInputException and ThrottlingException (GetGlossary: AccessDenied, EntityNotFound, InternalService, InvalidInput, Throttling) — ValidationException is NOT a modeled error of any of them. The recordings replayed by these checks show AWS treating such an identifier as an identifier that simply resolves to nothing rather than as a malformed one: it refuses with Error.Code EntityNotFoundException and, as the message, the JSON error document AWS serves for this surface — '{"Message":"Business glossary <GlossaryIdentifier> not found."}' for CreateGlossaryTerm and for GetGlossary, and '{"Message":"Business glossary term <Identifier> not found."}' for UpdateGlossaryTerm. In those templates the fixed text is the JSON envelope '{"Message":"Business glossary ' / '{"Message":"Business glossary term ' and ' not found."}'; the only variable part is the identifier copied verbatim from the request. The identifiers the recordings use (names containing '-' and longer than 36 characters) are the requests' own values and are not part of the requirement — the requirement is that an identifier the account holds no glossary/term for is answered EntityNotFoundException with that message, not rejected as malformed.
Emulator: the three calls are refused with Error.Code ValidationException instead — an error class none of these operations models — and the handlers' own not-found path never runs. The CreateGlossaryTerm handler (services/service-com-amazonaws-glue-awsglue/src/ops/create_glossary_term.rs lines 205-218) already builds exactly the right EntityNotFoundException via crate::state::glossary_not_found_message, so the refusal is being produced earlier, in the centralized deserialize -> validate step ahead of handle. Hypothesis: the shared constraint validator enforces the GlossaryId / GlossaryTermId @pattern and @length on the identifier members and emits ValidationException for a violation, short-circuiting the lookup.
Why: every SDK and every client branches on Error.Code. A caller that catches EntityNotFoundException to mean 'create the glossary first' / 'the term is gone' sees an error class the operation does not even model, so it falls through to its generic failure path; retry and idempotency wrappers that treat a validation error as permanently fatal and a not-found as recoverable take the wrong branch; and the message carries none of the '<id> not found' text clients parse. It also makes the emulator refuse identifier shapes AWS accepts and resolves, so any client that mints glossary ids in another format cannot even reach a not-found answer.
Fix: the identifier-constraint enforcement in the glue service crate's request walk for the glossary surface (the validate step ahead of handle for CreateGlossaryTerm, UpdateGlossaryTerm, GetGlossary, and the sibling GetGlossaryTerm / DeleteGlossaryTerm / DeleteGlossary readers) must not refuse an out-of-pattern/over-length identifier with an unmodeled ValidationException before the handler resolves it; the lookup must run and answer EntityNotFoundException with the existing glossary_not_found_message / term-not-found message, and no record may be vivified under the unresolvable id.
Traces: behavioral checks glue.glossary-term-create-missing-glossary-rejected, glue.glossary-term-missing-glossary-rejected, glue.glossary-term-update-nonexistent-rejected.

Cause 2 of 2: PutDataCatalogExportConfiguration accepts a second ENABLED write that names an encryption mode incompatible with the one already in force, answering 200 instead of refusing ConflictException.
AWS: Smithy binds ConflictException (client error, HTTP 400) to PutDataCatalogExportConfiguration alongside AccessDeniedException, InvalidInputException, InternalServiceException and ThrottlingException. The on-disk model's input binds ClientToken, S3TablesConfiguration, Assets, Lineage and DataQuality and documents no message text, so the refusal itself is recorded behavior only: the recording replayed by this check enables catalog export with SSE-S3 (ExportSetting ENABLED, EncryptionConfiguration SseAlgorithm AES256), then immediately asks to switch the still-settling configuration to SSE-KMS (SseAlgorithm 'aws:kms' with a KmsKeyArn), and AWS refuses that second write with Error.Code ConflictException whose message is the JSON error document '{"Message":"The existing table bucket <bucket> uses a different encryption configuration than the request."}' — fixed text around the export table bucket's name, which is the account-and-Region singleton Glue exports into ('aws-catalog' in the recording, a state value, not part of the template). After the refusal the configuration must still read back with the original SseAlgorithm AES256, and disabling then re-enabling with that SAME encryption mode must succeed.
Emulator: the switch to the incompatible SSE-KMS mode returns HTTP 200 with a normal PutDataCatalogExportConfiguration body, so the refusal never happens and the caller is told the re-encryption was accepted. The handler does carry a conflict path (services/service-com-amazonaws-glue-awsglue/src/ops/put_data_catalog_export_configuration.rs lines 238-261, via crate::state::export_table_bucket_encryption / export_encryption_differs), but it fires only when the request's encryption directive is bound AND an export table bucket already exists; neither holds for this call. Hypothesis: the request's encryption directive is read only from input.s3_tables_configuration.encryption_configuration, while the current Glue API this recording was taken against carries the directive as top-level ExportSetting / EncryptionConfiguration members the on-disk model does not bind — awsJson1.1 silently drops unknown members, so requested_encryption is None, nothing is compared, and the write is stored as a no-op success.
Why: this is the overly-permissive direction, which is the dangerous one. A caller told 200 believes the catalog's exported metadata is now protected by its own KMS key when it is in fact still under SSE-S3 (or unchanged entirely), so a compliance control that asserts 'export is SSE-KMS with key X' passes against the emulator and fails against AWS. Clients that retry on ConflictException while the setting settles never see the signal and cannot distinguish 'still applying' from 'applied'.
Fix: the PutDataCatalogExportConfiguration handler and its input binding in the glue service crate — bind the export setting and encryption directive the live API sends, then compare the requested encryption against the encryption in force for the account/Region export table bucket and refuse ConflictException with the '{"Message":"The existing table bucket <bucket> uses a different encryption configuration than the request."}' document, leaving the stored configuration untouched; a re-enable naming the encryption already in force must keep succeeding.
Traces: behavioral check glue.put-data-catalog-export-configuration-conflict-rejected.

No open issue covers either cause: a search of the open issues finds none naming the glossary surface and none naming the data-catalog export configuration. The nearest open glue bundle, 20261204T140928Z-glue-5-net-new-causes-connection-type-catalog.md, is about connection-type catalog read bodies and GetPlan script text and carries no replay key for any check listed here.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 673/720 passed (93.5%); service glue 355/365 with 10 failures, of which these four are the ones not already filed/owned.

Cause 1 — three failures, all under '### glue':
  [mismatch] glue.glossary-term-create-missing-glossary-rejected
    check_glue_glossary_term_create_missing_glossary_rejected.py line 48:
      assert code == "EntityNotFoundException"
    AssertionError: expected CreateGlossaryTerm under a missing glossary to be refused with EntityNotFoundException, got 'ValidationException'
    (the check then requires Error.Message == '{"Message":"Business glossary <GlossaryIdentifier> not found."}', and the same message for GetGlossary on that identifier — neither assertion was reached)
  [mismatch] glue.glossary-term-missing-glossary-rejected
    check_glue_glossary_term_missing_glossary_rejected.py line 23:
      assert code == "EntityNotFoundException"
    AssertionError: expected EntityNotFoundException, got 'ValidationException'
    (CreateGlossaryTerm(GlossaryIdentifier='gl-<nonexistent>', Name='OrphanTerm'); expected message '{"Message":"Business glossary gl-<nonexistent> not found."}')
  [mismatch] glue.glossary-term-update-nonexistent-rejected
    check_glue_glossary_term_update_nonexistent_rejected.py line 19:
      assert code == "EntityNotFoundException"
    AssertionError: ValidationException
    (UpdateGlossaryTerm(Identifier='gt-<nonexistent>', Name='ShouldNotApply'); expected message '{"Message":"Business glossary term gt-<nonexistent> not found."}')
All three positive controls (CreateGlossary -> CreateGlossaryTerm -> GetGlossaryTerm / UpdateGlossaryTerm on real ids) are in the same check files and were not reached.

Cause 2 — one failure under '### glue':
  [mismatch] glue.put-data-catalog-export-configuration-conflict-rejected
    check_glue_put_data_catalog_export_configuration_conflict_rejected.py line 118:
    AssertionError: expected the call to be rejected, but it succeeded with {'ResponseMetadata': {'HTTPStatusCode': 200, 'HTTPHeaders': {'content-type': 'application/x-amz-json-1.1', 'content-length': '151', ...}, 'RetryAttempts': 0}}
  The refused call is PutDataCatalogExportConfiguration(ExportSetting='ENABLED', EncryptionConfiguration={'SseAlgorithm': 'aws:kms', 'KmsKeyArn': <a key created in the same check>}) issued immediately after PutDataCatalogExportConfiguration(ExportSetting='ENABLED', EncryptionConfiguration={'SseAlgorithm': 'AES256'}) succeeded. Expected Error.Code ConflictException and Error.Message '{"Message":"The existing table bucket aws-catalog uses a different encryption configuration than the request."}' (bucket name is the account/Region export singleton, a state value); got HTTP 200. The follow-on assertions — GetDataCatalogExportConfiguration still reporting EncryptionConfiguration.SseAlgorithm 'AES256', and the DISABLED -> ENABLED(AES256) positive control — were not reached. The request id, date header and KMS key ARN in the output above are per-run values and are not part of the requirement.

## Steps to Reproduce
Cause 1:
1. Clone this checkout and boot the emulator from it.
2. POST AWSGlue.CreateGlossaryTerm with {"GlossaryIdentifier": "gl-nonexistent-<suffix>", "Name": "OrphanTerm"} — an identifier the account holds no glossary for (the recordings use ids containing '-' and longer than 36 characters, which AWS resolves rather than rejects).
3. Observe Error.Code 'ValidationException'; AWS answers Error.Code 'EntityNotFoundException' with Error.Message '{"Message":"Business glossary gl-nonexistent-<suffix> not found."}'.
4. GET/POST AWSGlue.GetGlossary with that same Identifier: it must answer EntityNotFoundException with the identical message, proving nothing was vivified under the id.
5. POST AWSGlue.UpdateGlossaryTerm with {"Identifier": "gt-nonexistent-<suffix>", "Name": "ShouldNotApply"}: expect EntityNotFoundException with '{"Message":"Business glossary term gt-nonexistent-<suffix> not found."}', not ValidationException.
6. Positive controls that must keep passing: CreateGlossary -> CreateGlossaryTerm -> GetGlossaryTerm returns the term's GlossaryId and Name; UpdateGlossaryTerm on a real term id applies and GetGlossaryTerm reflects the new Name.
7. Re-replay behavioral checks glue.glossary-term-create-missing-glossary-rejected, glue.glossary-term-missing-glossary-rejected, glue.glossary-term-update-nonexistent-rejected.

Cause 2:
8. Call PutDataCatalogExportConfiguration with ExportSetting ENABLED and EncryptionConfiguration {SseAlgorithm: 'AES256'} and let it succeed.
9. Immediately call PutDataCatalogExportConfiguration again with ExportSetting ENABLED and EncryptionConfiguration {SseAlgorithm: 'aws:kms', KmsKeyArn: <any KMS key ARN>}.
10. Observe HTTP 200; AWS refuses with HTTP 400 / ConflictException and the message '{"Message":"The existing table bucket <export table bucket> uses a different encryption configuration than the request."}'.
11. Then GetDataCatalogExportConfiguration: EncryptionConfiguration.SseAlgorithm must still be 'AES256' (the rejected switch left no effect), and PutDataCatalogExportConfiguration DISABLED followed by ENABLED with {SseAlgorithm: 'AES256'} must succeed and read back ExportSetting 'ENABLED'.
12. Re-replay behavioral check glue.put-data-catalog-export-configuration-conflict-rejected.
