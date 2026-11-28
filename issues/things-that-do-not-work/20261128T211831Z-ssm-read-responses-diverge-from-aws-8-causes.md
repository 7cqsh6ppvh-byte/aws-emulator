Issue-Source: trace-sweep-divergence
Issue-Trace: ssm-association-create-and-list
Issue-Step: setup#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ssm-association-create-and-list ssm-association-lifecycle-listing ssm-automation-filter-steps-and-complete ssm-automation-lifecycle-describe-steps-and-stop ssm-automation-loop-document-validation ssm-automation-signal-stopstep-and-invalid-filter-error ssm-automation-stop-and-signal-error-paths ssm-document-create-describe-delete ssm-document-duplicate-create-error ssm-document-permission-share-and-revoke ssm-document-permission-share-workflow ssm-document-sharing-workflow ssm-document-with-metadata-and-force-delete ssm-execution-preview-automation-workflow ssm-start-execution-preview-basic-success create-document-requires-name-grammar ssm-document-requires-version-name-pattern ssm-automation-execution-preview-multiple-isolated ssm-document-permission-max-results-range ssm-describe-parameters-filters-maxresults-and-pagination ssm-list-commands-instanceid-filter-and-maxresults
Issue-Shape-Id: com.amazonaws.ssm#AmazonSSM
Issue-Key: ssm|CreateDocument|2xx->2xx|$.DocumentDescription.DocumentId
Issue-Key: ssm|DescribeDocument|2xx->2xx|$.Document.DocumentId
Issue-Key: ssm|DescribeParameters|2xx->2xx|$.Parameters[*]
Issue-Key: ssm|GetCommandInvocation|2xx->2xx|$.ExecutionStartDateTime
Issue-Related: 20261127T234429Z-ssm-document-read-projections-omit-modeled-members-and.md
Issue-Commit: da4eca18c0bb5490fdd2bdc19e101a940fec755a

# SSM read responses diverge from AWS: 8 causes across document, parameter and command reads

> _Note: this issue was identified against the code base at commit `da4eca18c0bb5490fdd2bdc19e101a940fec755a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDocument

## Description
Eight net-new wire causes in the SSM read path, all on steps the emulator answers 200: the document projections (CreateDocument / DescribeDocument) drop members AWS always sends and invent values AWS does not send, a filtered+paged DescribeParameters page comes back with no parameters at all, and a command invocation's ISO-8601 StringDateTime is rendered in a shape AWS never emits. Bundled because they are all the SSM read/serialize layer of one service.

Related but NOT covering any of these: open issue 20261127T234429Z-ssm-document-read-projections-omit-modeled-members-and.md owns the CloudProviders / Category / seeded-catalog clusters of the same operations; the keys below (DocumentId, SchemaVersion, PlatformTypes, Requires) are unowned by it, which is why the replay reports them with no owner.

Cause 1 of 8: CreateDocument omits DocumentDescription.DocumentId.
AWS: the CreateDocument response carries a DocumentId for the document just created (recorded behavior only - the on-disk Smithy DocumentDescription structure does not model a DocumentId member, so the recording is the requirement; the corpus asserts its shape, not a literal value).
Emulator: DocumentDescription.DocumentId is absent from every CreateDocument response (this cluster alone covers 15 recorded steps across the association, automation, document-lifecycle, permission and execution-preview fixtures).
Why: a client that keys a created document by its service-assigned identity reads null and has no stable handle for the document other than its name, so identity-based lookups and comparisons against a later read fail.
Fix: the CreateDocument response projection / document state record (the document's generated id must be stored and serialized).
Traces: ssm-association-create-and-list#setup#1.

Cause 2 of 8: DescribeDocument omits Document.DocumentId.
AWS: the DescribeDocument response carries the same DocumentId for the document (recorded behavior only, as in cause 1).
Emulator: Document.DocumentId absent on every describe (15 recorded steps).
Why: the value cannot be recovered by re-reading the document, so the gap in cause 1 is permanent for a client.
Fix: the DescribeDocument response projection, reading the id from the document state record.
Traces: ssm-association-create-and-list#setup#2.

Cause 3 of 8: CreateDocument also omits SchemaVersion and pads PlatformTypes.
AWS: DocumentDescription.SchemaVersion is always present (Smithy: DocumentDescription$SchemaVersion, target DocumentSchemaVersion, pattern ^([0-9]+)\\.([0-9]+)$; the recording shows the member present and empty when the submitted content declares no schemaVersion), and DocumentDescription.PlatformTypes lists only the platforms the document content actually declares - for the probed content, none.
Emulator: SchemaVersion absent, and PlatformTypes is a fixed three-element list Windows, Linux, MacOS for every document regardless of content.
Why: a client that selects or filters documents by platform picks a document for platforms it does not support, and a client reading SchemaVersion sees null where AWS always sends a value.
Fix: the CreateDocument response serializer / document projection (derive PlatformTypes from the parsed content instead of a constant; always emit SchemaVersion).
Traces: create-document-requires-name-grammar#task#7 (also ssm-document-requires-version-name-pattern#task#7).

Cause 4 of 8: DescribeDocument repeats cause 3 on the describe path.
AWS: Document.SchemaVersion present, Document.PlatformTypes only the declared platforms.
Emulator: SchemaVersion absent; PlatformTypes padded with Windows, Linux, MacOS.
Why: the same read is wrong on both paths, so the value cannot be recovered by re-reading.
Fix: the DescribeDocument response serializer / document projection.
Traces: create-document-requires-name-grammar#task#8 (also ssm-document-requires-version-name-pattern#task#8).

Cause 5 of 8: CreateDocument rewrites Requires[].Name into an ARN.
AWS: the Requires list is echoed as submitted - the required document's plain name together with its Version. Smithy: DocumentRequires$Name is required, targets DocumentARN with pattern ^[a-zA-Z0-9_\\-.:/]{3,128}$ and is documented as "The name of the required SSM document. The name can be an ARN" - i.e. the submitted spelling is preserved, it is not normalised to an ARN.
Emulator: stores and returns Requires[0].Name as arn:aws:ssm:<region>:<account>:document/<submitted-name>, so the entry read back is not the entry submitted.
Why: a client that compares the Requires entry it sent with the entry returned, or feeds it into a later CreateDocument/UpdateDocument, no longer matches, because the identifier changed shape.
Fix: the CreateDocument handler / document state write - persist the submitted Requires name verbatim.
Traces: create-document-requires-name-grammar#task#9.

Cause 6 of 8: DescribeDocument returns the ARN-rewritten Requires entry.
AWS: Document.Requires[].Name is the plain document name as submitted.
Emulator: returns the ARN form, confirming the rewrite is persisted rather than a serializer accident.
Why: the submitted-vs-returned mismatch of cause 5 survives a re-read.
Fix: the document state record for Requires plus the DescribeDocument projection.
Traces: create-document-requires-name-grammar#task#10.

Cause 7 of 8: a filtered, MaxResults-bounded DescribeParameters page returns no parameters.
AWS: DescribeParameters returns the parameters matching the request's ParameterFilters, up to MaxResults per page, and a NextToken for the remainder (Smithy: DescribeParametersRequest members ParameterFilters, MaxResults @range 1..50, NextToken; output Parameters is a list of ParameterMetadata with Name, ARN, Type, Tier, DataType, Version, Policies, LastModifiedDate, LastModifiedUser). In the recording the step returns the five parameters that match.
Emulator: answers 200 with no Parameters at all - every expected element is missing and nothing is returned in its place, so the page is empty.
Why: a client enumerating Parameter Store with filters and paging silently sees an empty inventory; parameters that exist are invisible, which is worse than an error because there is nothing to retry on.
Fix: the DescribeParameters handler - its ParameterFilters application and its page/NextToken continuation over the parameter state (a page built for a continuation token or a filter combination must still yield the matching stored parameters).
Traces: ssm-describe-parameters-filters-maxresults-and-pagination#task#9.

Cause 8 of 8: GetCommandInvocation renders ExecutionStartDateTime in a shape AWS does not emit.
AWS: ExecutionStartDateTime is a string, not a timestamp (Smithy: GetCommandInvocationResult$ExecutionStartDateTime targets StringDateTime, documented "Date and time are written in ISO 8601 format", with a fixed-width fractional-second field in the recorded responses, e.g. 2026-11-28T21:10:08.380Z; empty when the plugin has not started). The corpus asserts the value's shape, not its literal clock reading.
Emulator: emits the fraction with trailing zeros trimmed - 2026-11-28T21:10:08.38Z - a two-digit fractional field that is a different lexical shape from the recorded one (and outside the modeled StringDateTime pattern, which admits at most one fractional digit).
Why: a client parsing these strings with a fixed ISO-8601 pattern (the SDKs and most date parsers use a fixed-width millisecond field for StringDateTime members) fails to parse the value or reads the wrong sub-second magnitude. Hypothesis: the serializer formats the instant with a trailing-zero-trimming formatter rather than a fixed three-digit millisecond format.
Fix: the SSM StringDateTime serializer used by the command-invocation projection (GetCommandInvocation / ListCommandInvocations ExecutionStartDateTime, ExecutionEndDateTime, ExecutionElapsedTime).
Traces: ssm-list-commands-instanceid-filter-and-maxresults#setup#14.

Note on values: hosts, ports, account ids, generated document/parameter names and clock readings in the evidence below are one run's fill-ins, not requirements; the requirements are the presence of the members, the platform/requires derivation, the non-empty filtered page and the fixed-width ISO-8601 fractional field.

## Evidence
Replay of trace set simparity-wire-aws-v1 (340 fixtures, 1827 steps, score 83.6%) against the emulator built from this checkout. All eight clusters are 200->200 body mismatches with no owner and no stub.

Cause 1 (ssm-association-create-and-list#setup#1, CreateDocument, 200->200): $.DocumentDescription.DocumentId missing (expected a shaped value, got None). Cluster covers 15 steps: ssm-association-create-and-list#setup#1, ssm-association-lifecycle-listing#setup#1, ssm-automation-filter-steps-and-complete#task#1, ssm-automation-lifecycle-describe-steps-and-stop#setup#1, ssm-automation-loop-document-validation#task#4, ssm-automation-signal-stopstep-and-invalid-filter-error#task#1, ssm-automation-stop-and-signal-error-paths#setup#1, ssm-document-create-describe-delete#task#1, ssm-document-duplicate-create-error#setup#1, ssm-document-permission-share-and-revoke#setup#1, ssm-document-permission-share-workflow#task#1, ssm-document-sharing-workflow#setup#1, ssm-document-with-metadata-and-force-delete#setup#1, ssm-execution-preview-automation-workflow#task#1, ssm-start-execution-preview-basic-success#task#1.

Cause 2 (ssm-association-create-and-list#setup#2, DescribeDocument, 200->200): $.Document.DocumentId missing. Cluster covers 15 steps (ssm-association-create-and-list#setup#2 ... ssm-start-execution-preview-basic-success#task#3).

Cause 3 (create-document-requires-name-grammar#task#7, CreateDocument, 200->200): $.DocumentDescription.DocumentId missing; $.DocumentDescription.SchemaVersion missing (expected present/empty, got None); $.DocumentDescription.PlatformTypes[0..2] extra ('Windows','Linux','MacOS' returned where the recording has none). Also affects ssm-document-requires-version-name-pattern#task#7.

Cause 4 (create-document-requires-name-grammar#task#8, DescribeDocument, 200->200): the same keys under $.Document. Also affects ssm-document-requires-version-name-pattern#task#8.

Cause 5 (create-document-requires-name-grammar#task#9, CreateDocument, 200->200): $.DocumentDescription.Requires[0] expected {'Name': '<submitted-document-name>', 'Version': '1'}, got {'Name': 'arn:aws:ssm:<region>:<account>:document/<submitted-document-name>', 'Version': '1'} (recorded run: arn:aws:ssm:us-west-2:000000000000:document/sim2real-probe-ssm-reqschema-dec5a636); plus DocumentId/SchemaVersion/PlatformTypes as in cause 3.

Cause 6 (create-document-requires-name-grammar#task#10, DescribeDocument, 200->200): same ARN-rewritten entry under $.Document.Requires[0].

Cause 7 (ssm-describe-parameters-filters-maxresults-and-pagination#task#9, DescribeParameters, 200->200): $.Parameters[0..4] all missing - expected five ParameterMetadata entries (each with ARN, Name, Type 'String', Tier 'Standard', DataType 'text', Version 1, Policies [], shaped LastModifiedDate/LastModifiedUser), got None. No 'extra' keys, i.e. the emulator returned an empty parameter list for the page.

Cause 8 (ssm-list-commands-instanceid-filter-and-maxresults#setup#14, GetCommandInvocation, 200->200): $.ExecutionStartDateTime value_mismatch - the recorded value is shape-asserted ISO-8601 with a fixed-width fractional field, the emulator returned '2026-11-28T21:10:08.38Z' (two fractional digits, trailing zero trimmed), which fails the shape assertion.

## Steps to Reproduce
1. Clone this checkout, boot the emulator and replay the wire corpus (replay_wire_corpus) for trace set simparity-wire-aws-v1.
2. Causes 1-2: fixture ssm-association-create-and-list, steps setup#1 (CreateDocument) and setup#2 (DescribeDocument) - inspect DocumentDescription.DocumentId / Document.DocumentId.
3. Causes 3-6: fixture create-document-requires-name-grammar, steps task#7, task#8, task#9, task#10 - create a document that carries a Requires entry, then describe it; inspect SchemaVersion, PlatformTypes and Requires[0].Name.
4. Cause 7: fixture ssm-describe-parameters-filters-maxresults-and-pagination, step task#9 - DescribeParameters with ParameterFilters and MaxResults paging; the response has an empty Parameters list where the recording returns five parameters.
5. Cause 8: fixture ssm-list-commands-instanceid-filter-and-maxresults, step setup#14 - GetCommandInvocation; inspect the fractional-second field of ExecutionStartDateTime.
