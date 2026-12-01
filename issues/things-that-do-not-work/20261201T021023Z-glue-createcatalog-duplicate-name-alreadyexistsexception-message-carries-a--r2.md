Issue-Severity: LOW
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: glue.catalog-duplicate-create-rejected
Issue-Shape-Id: com.amazonaws.glue#AWSGlue
Issue-Key: glue.catalog-duplicate-create-rejected|run#16|AssertionError|assert message == expected_message, (
Issue-Commit: 7548c84c06b183eee2435460c0a00bfa3c8570f1

# glue CreateCatalog duplicate-name AlreadyExistsException message carries a terminal period ('Catalog already exists.') where this recording pins 'Catalog already exists'

> _Note: this issue was identified against the code base at commit `7548c84c06b183eee2435460c0a00bfa3c8570f1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateCatalog

## Description
REOPENS 20261127T210614Z-glue-createcatalog-duplicate-name-alreadyexistsexception-message-is-served.md: its fix left the call refused. The refusal class is right (HTTP 400 / AlreadyExistsException) and the stored catalog is left alone; what that fix changed — the terminal punctuation of the refusal's Message — is exactly what check glue.catalog-duplicate-create-rejected now fails on, in the opposite direction. This is the third flip of one constant between two suite recordings that disagree (see also the fixed 20261122T104827Z-glue-createcatalog-duplicate-name-alreadyexistsexception-message-carries-a.md); the open work is to RECONCILE the two recordings behind one constant with a regression guard, not to flip the text a fourth time.

Cause 1 of 1: CreateCatalog's duplicate-name AlreadyExistsException Message is served with a terminal period this recording does not carry.
  AWS:      Smithy (com.amazonaws.glue#AWSGlue): CreateCatalog input {Name (CatalogNameString, required, @length 1..64, @pattern ^(?!(.*[.\/\\]|aws:)).*$), CatalogInput (required), Tags (TagsMap, @length 0..50)}; modeled errors include AlreadyExistsException (client, HTTP 400, documented only as "A resource to be created or added already exists."). The model does not state the message string, so the wording is recorded behavior only. In THIS check's recording a CreateCatalog whose Name is already held by a catalog in the same Data Catalog is answered HTTP 400, Error.Code AlreadyExistsException, Error.Message exactly `Catalog already exists` — the whole message is FIXED text with NO terminal period and no request- or state-derived part (no catalog name, id, account or timestamp). The same recording requires GetCatalog on an absent catalog id to answer EntityNotFoundException with Message `Catalog not found.` (that one IS period-terminated), so the punctuation is not uniform across Glue catalog messages and cannot be normalised service-wide.
  Emulator: status 400 and code AlreadyExistsException are correct, but the Message served is `Catalog already exists.` — the same fixed text with a trailing '.' appended. Replay: "AssertionError: expected CreateCatalog's duplicate-name message 'Catalog already exists', got 'Catalog already exists.'".
  Why:      an error message is part of the error contract. A client, test suite, log scraper or Hive/Spark metastore shim that matches AWS's exact duplicate-catalog sentence to classify a create as a harmless duplicate does not match the emulator's sentence, so a correctly-detected duplicate surfaces as an unrecognized failure and the caller takes the wrong branch (aborting instead of continuing with the existing catalog).
  Fix:      the shared Glue message constant the CreateCatalog handler's duplicate-name branch formats (crate::state::messages::CATALOG_ALREADY_EXISTS), not the handler's control flow, which already selects the right error, already refuses before writing, and already leaves the stored definition untouched. Because two suite recordings pin opposite punctuation for this one constant, the fix must decide which recording governs and pin that decision beside the constant (a regression guard / test naming both check ids) so the next pass does not flip it back.
  Traces:   check glue.catalog-duplicate-create-rejected (verdict: mismatch). Branch: services/service-com-amazonaws-glue-awsglue/src/ops/create_catalog.rs lines 278-284 (AlreadyExistsException built from crate::state::messages::CATALOG_ALREADY_EXISTS); the constant lives in services/service-com-amazonaws-glue-awsglue/src/state/messages.rs. The conflicting recording is check glue.create-catalog-duplicate-name-rejected, whose issue 20261127T210614Z-... is marked fixed.

## Evidence
Check glue.catalog-duplicate-create-rejected (verdict: mismatch), failing at check_glue_catalog_duplicate_create_rejected.py line 53:
  AssertionError: expected CreateCatalog's duplicate-name message 'Catalog already exists', got 'Catalog already exists.'

Expected (this recording): HTTP 400 / Error.Code = "AlreadyExistsException" / Error.Message = "Catalog already exists"
Actual (emulator):         HTTP 400 / Error.Code = "AlreadyExistsException" / Error.Message = "Catalog already exists."

Fixed text vs values: the entire message is fixed text and embeds no value from the request or from state; the only divergence is the extra terminal '.'. The assertions before it passed — the s3tables table bucket was created, CreateCatalog with a FederatedCatalog input (ConnectionName "aws:s3tables", Identifier = the bucket ARN) returned 200, GetCatalog reported the freshly-created Description (positive control), and the duplicate create was refused with the correct code.

Not reached because the check aborts on this assertion, so still unverified by this replay: that the rejected create leaves the original catalog's Description unchanged; that DeleteCatalog then makes GetCatalog answer EntityNotFoundException with Message "Catalog not found."; that the identical create succeeds once the name conflict is lifted; and the distinct-name positive control.

## Steps to Reproduce
1. Boot the emulator and point an AWS SDK/CLI at it.
2. aws s3tables create-table-bucket --name <unique-bucket>; note the returned ARN.
3. aws glue create-catalog --name <unique-catalog> --catalog-input '{"Description":"original catalog description","FederatedCatalog":{"ConnectionName":"aws:s3tables","Identifier":"<bucket arn>"}}' -> 200.
4. aws glue get-catalog --catalog-id <unique-catalog> -> control: Description is "original catalog description".
5. Re-issue create-catalog with the SAME --name and a different Description.
6. Observe the refusal: HTTP 400, Code AlreadyExistsException (correct), Message "Catalog already exists." — the recording behind this check pins "Catalog already exists" with no terminal period.
7. Or replay the suite check glue.catalog-duplicate-create-rejected (and note that glue.create-catalog-duplicate-name-rejected pins the opposite punctuation, so both must be reconciled by one decision).
