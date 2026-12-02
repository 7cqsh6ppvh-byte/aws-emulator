Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ssm.add-tags-to-parameter-tag-list-bounds-rejected ssm.describe-parameters-legacy-filter-value-count-bounds-rejected ssm.put-inventory-context-key-over-64-characters-rejected ssm.put-parameter-data-type-over-128-chars-rejected
Issue-Shape-Id: com.amazonaws.ssm#AmazonSSM
Issue-Key: ssm.add-tags-to-parameter-tag-list-bounds-rejected|run#18|AssertionError|assert (code, framed) == ("ValidationException", True), (
Issue-Key: ssm.describe-parameters-legacy-filter-value-count-bounds-rejected|_rejected_with#14|AssertionError|raise AssertionError(f"expected a refusal, but the call answered {outcome!r}")
Issue-Key: ssm.put-inventory-context-key-over-64-characters-rejected|run#17|AssertionError|code == "UnsupportedInventoryItemContextException"
Issue-Key: ssm.put-parameter-data-type-over-128-chars-rejected|_refusal#19|AssertionError|raise AssertionError(f"the call was expected to be refused but returned {answer!r}")
Issue-Commit: 81edca1a9f760e10b0f8d9721df6f9f656dcf964

# ssm: 4 net-new causes — AddTagsToResource's 1000-entry Tags bound is refused as TooManyTagsError, a 50-value legacy DescribeParameters filter is served, PutInventory's unsupported-Context message is the model's doc text, and an over-long PutParameter DataType is accepted

> _Note: this issue was identified against the code base at commit `81edca1a9f760e10b0f8d9721df6f9f656dcf964`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AddTagsToResource

## Description
Four independent root causes in the ssm emulator, all found by the behavioral replay. Each must be closed before this issue is submitted.

=== Cause 1 of 4: AddTagsToResource refuses an over-long Tags list with TooManyTagsError and an empty message instead of the modelled constraint ValidationException ===
AWS:      Smithy: AddTagsToResource.Tags targets TagList with @length min 0 max 1000 (required). A request whose Tags list exceeds that bound is refused by modelled constraint validation, before the operation's own tag-merge logic, with HTTP 400 and error code `ValidationException`. The message is the standard counted constraint envelope: fixed text `1 validation error detected: Value at 'tags' failed to satisfy constraint: Member must have length less than or equal to ` followed by the bound taken from the model (`1000`); the member path `tags` is the lowerCamel input member name. The modelled `TooManyTagsError` (client, HTTP 400) is a DIFFERENT refusal: its Smithy documentation is "The Targets parameter includes too many tags. Remove one or more tags and try the command again.", and it covers a merge that would take the addressed resource past its own per-resource tag maximum — not the length of the request list. The handler's own module doc in the checkout states this split: "A `Tags` list past the length the modelled `TagList` admits is the boundary walk's own refusal, stated before this handler runs."
Emulator: a 1001-entry Tags list is answered with error code `TooManyTagsError` and an EMPTY message (`''`), i.e. the request reached the handler's per-resource ceiling check and the modelled list-length constraint never ran.
Why:      a client that distinguishes a malformed request (ValidationException — fix the request) from a resource at its tag ceiling (TooManyTagsError — remove tags from the resource first) takes the wrong branch, and any client that surfaces the error message to a user or log gets an empty string instead of the member path and bound that tell it which input was wrong.
Fix:      the modelled-constraint validation for AddTagsToResourceRequest.Tags in the ssm service crate's request boundary walk, which must refuse before `AddTagsToResource::handle` runs; the handler must keep TooManyTagsError only for the per-resource ceiling.
Traces:   ssm.add-tags-to-parameter-tag-list-bounds-rejected (handler file: services/service-com-amazonaws-ssm-amazonssm/src/ops/add_tags_to_resource.rs, module doc lines 15-18). Because the first refusal diverged, the check's SECOND assertion in the same operation was never reached and is unverified: a Tags list of exactly 1000 entries must still be refused `ValidationException` with the 200-entry added-tags bound, message `1 validation error detected: Value '{<the submitted Key=Value entries, comma-space separated, in no documented order>}' at 'addedTags' failed to satisfy constraint: Member must have length less than or equal to 200`, and neither refused request may attach a tag.

=== Cause 2 of 4: DescribeParameters serves a deprecated-Filters Name filter of 50 Values instead of refusing it ===
AWS:      Smithy: DescribeParameters.Filters targets ParametersFilterList of ParametersFilter; ParametersFilter.Values targets ParametersFilterValueList with @length min 1 max 50 (required). Recorded behavior: a legacy (deprecated `Filters`) Name filter carrying 50 values is refused with HTTP 400, error code `ValidationException`, message `The input query conditions are invalid.` — that message is entirely fixed text with no variable part. A legacy Name filter of 51 values instead fails the modelled list bound: `ValidationException` with `1 validation error detected: Value '[<the submitted values, comma-space separated>]' at 'filters.1.member.values' failed to satisfy constraint: Member must have length less than or equal to 50` (fixed text plus the echoed values from the request, the member path, and the bound from the model). A legacy filter with an EMPTY Values list fails the min bound: `ValidationException` with `1 validation error detected: Value '[]' at 'filters.1.member.values' failed to satisfy constraint: Member must have length greater than or equal to 1`. One or two Values is accepted and matches normally.
Emulator: a legacy Name filter of 50 values is ACCEPTED — HTTP 200 with a normal `Parameters` list (the one matching parameter) and no error at all.
Why:      a client reading the deprecated Filters surface believes a 50-value name query is a supported way to batch-resolve parameter names. Against AWS that query always fails, so code written and tested against the emulator breaks on the first real call; and because the emulator answers 200, the client never sees that it must fall back to `ParameterFilters` or to batched smaller queries.
Fix:      the DescribeParameters handler's legacy-`Filters` validation in the ssm service crate (services/service-com-amazonaws-ssm-amazonssm/src/ops/describe_parameters.rs), plus the modelled @length min/max 1..50 constraint on ParametersFilter.Values in the request boundary walk for the 51-value and empty-list cases.
Traces:   ssm.describe-parameters-legacy-filter-value-count-bounds-rejected. The 51-value and empty-Values assertions sit after the diverging one and are therefore unverified.

=== Cause 3 of 4: PutInventory's UnsupportedInventoryItemContextException message is the Smithy documentation string rather than AWS's refusal text, and never names the inventory type ===
AWS:      Smithy: PutInventory models `UnsupportedInventoryItemContextException` (errorKind client, httpError 400) with members `TypeName` (InventoryItemTypeName, pattern ^(AWS|Custom):.*$) and `Message`. Recorded behavior: supplying a `Context` map on a `Custom:`-prefixed inventory type is refused with that code and a message whose fixed text is `Inventory item context is not supported for inventory type (` … `).`, with the inventory type name from the request's `Items[].TypeName` inside the parentheses. The error carries the type name precisely because the error shape has a `TypeName` member.
Emulator: returns the right code but a message copied verbatim from the error shape's Smithy DOCUMENTATION: `The Context attribute that you specified for the InventoryItem isn't allowed for this inventory type. You can only use the Context attribute with inventory types like AWS:ComplianceItem.` It names no inventory type at all, and it does not begin `Inventory item context is not supported for inventory type (` nor end `).`
Why:      the message is a requirement, and this one differs from AWS's wording for the error class. A client that submits several items in one PutInventory call cannot tell which inventory type was rejected, because the type name — the only variable part of AWS's message — is absent; log scrapers and error-matching code keyed on AWS's wording never match. Using a shape's doc prose as the runtime message is a pattern likely repeated across this crate's error channel.
Fix:      the UnsupportedInventoryItemContextException construction in the PutInventory handler's Context validation (services/service-com-amazonaws-ssm-amazonssm/src/ops/put_inventory.rs) — it must render AWS's refusal text and populate the error's TypeName member from the offending item, not fall back to the modelled doc string.
Traces:   ssm.put-inventory-context-key-over-64-characters-rejected. The check's later assertion is unverified because this one diverged first: a 65-character Context KEY must be refused `ValidationException` with `1 validation error detected: Value '<the echoed Context map>' at 'items.1.member.context' failed to satisfy constraint: Map keys must satisfy constraint: [Member must have length less than or equal to 64, Member must have length greater than or equal to 1, Member must satisfy regular expression pattern: ^([\s\S]*)$]` — consistent with Smithy InventoryItemContentContext, whose key AttributeName carries @length min 1 max 64. Both refusals must leave the already-stored entries for that type unchanged.

=== Cause 4 of 4: PutParameter accepts a DataType past its 128-character bound and creates the parameter ===
AWS:      Smithy: PutParameter.DataType targets ParameterDataType, a string with @length min 0 max 128. A DataType of 129 characters is refused with HTTP 400, error code `ValidationException`, message `1 validation error detected: Value '<the submitted dataType>' at 'dataType' failed to satisfy constraint: Member must have length less than or equal to 128` — fixed envelope text, with the echoed value from the request, the lowerCamel member path `dataType`, and the bound from the model. A DataType of exactly 128 characters clears the length bound but, when it is not one of the supported data type names, is still refused `ValidationException` with `The following data type is not supported: <the submitted dataType>. (Data type names are all lowercase.)` — fixed text around the request's value. Neither refused create may mint a parameter: a following GetParameter on either name must answer `ParameterNotFound` with an empty message. A supported DataType (`text`) is stored and reported back by GetParameter.
Emulator: the 129-character DataType is ACCEPTED — HTTP 200 with body `{"Version":1,"Tier":"Standard"}` — and the parameter is created.
Why:      parameters are created carrying a DataType AWS would never store, so a later GetParameter/DescribeParameters reports a value no real account can hold, and infrastructure code that relies on PutParameter rejecting a bad `DataType` (for example one templated from user input) silently writes garbage. Code written against the emulator then fails on the first real call.
Fix:      the modelled @length 0..128 constraint on PutParameterRequest.DataType in the ssm request boundary walk, plus the supported-data-type-name check in the PutParameter handler (services/service-com-amazonaws-ssm-amazonssm/src/ops/put_parameter.rs) for the at-limit-but-unsupported case; neither path may persist a parameter. This is distinct from open issue 20261129T104141Z-kms-ssm-putparameter-s-empty-keyid-validationexception-lists.md, which concerns the ordering and pattern rendering of PutParameter's KeyId refusal, not DataType.
Traces:   ssm.put-parameter-data-type-over-128-chars-rejected. The 128-character unsupported-DataType assertion and the two ParameterNotFound reads sit after the diverging one and are unverified.

## Evidence
Cause 1 — ssm.add-tags-to-parameter-tag-list-bounds-rejected
  Expected: ('ValidationException', "1 validation error detected: Value at 'tags' failed to satisfy constraint: Member must have length less than or equal to 1000")
  Actual:   AssertionError: 1000 tags gave 'TooManyTagsError': ''
  (replay asserted at check line 82 after AddTagsToResource with 1001 Tags entries)

Cause 2 — ssm.describe-parameters-legacy-filter-value-count-bounds-rejected
  Expected: ('ValidationException', 'The input query conditions are invalid.') for Filters=[{'Key':'Name','Values':[50 values]}]
  Actual:   AssertionError: expected a refusal, but the call answered {'Parameters': [{'Name': '/sim2real-legacyvals-.../present', 'ARN': 'arn:aws:ssm:us-west-2:...:parameter/...', 'Type': 'String', 'Version': 1, 'Tier': 'Standard', 'Policies': [], 'DataType': 'text'}], 'ResponseMetadata': {'HTTPStatusCode': 200, ...}}
  (HTTP 200 where AWS answers HTTP 400)

Cause 3 — ssm.put-inventory-context-key-over-64-characters-rejected
  Expected: code 'UnsupportedInventoryItemContextException' with a message starting "Inventory item context is not supported for inventory type (", ending ").", and containing the request's TypeName (Custom:<name>)
  Actual:   AssertionError: a 64-character Context key on a custom type was answered 'UnsupportedInventoryItemContextException': "The Context attribute that you specified for the InventoryItem isn't allowed for this inventory type. You can only use the Context attribute with inventory types like AWS:ComplianceItem."
  (correct code, message is the Smithy doc string for the error shape; no TypeName present)

Cause 4 — ssm.put-parameter-data-type-over-128-chars-rejected
  Expected: ('ValidationException', "1 validation error detected: Value '<129-char dataType>' at 'dataType' failed to satisfy constraint: Member must have length less than or equal to 128")
  Actual:   AssertionError: the call was expected to be refused but returned {'Version': 1, 'Tier': 'Standard', 'ResponseMetadata': {'HTTPStatusCode': 200, 'HTTPHeaders': {'content-type': 'application/x-amz-json-1.1', 'content-length': '31', ...}}}
  (HTTP 200 and a created parameter where AWS answers HTTP 400 and creates nothing)

Model citations used (services/service-com-amazonaws-ssm-amazonssm/smithy-model/com-amazonaws-ssm-amazonssm.json):
  AddTagsToResource.Tags -> TagList @length{min 0, max 1000}; errors include TooManyTagsError (client, 400, doc "The Targets parameter includes too many tags...")
  ParametersFilter.Values -> ParametersFilterValueList @length{min 1, max 50}
  InventoryItem.Context -> InventoryItemContentContext @length{min 0, max 50}, key AttributeName @length{min 1, max 64}
  UnsupportedInventoryItemContextException: client, httpError 400, members {TypeName: InventoryItemTypeName, Message: String}
  PutParameter.DataType -> ParameterDataType @length{min 0, max 128}

## Steps to Reproduce
Boot the emulator and point an ssm client at it (us-west-2, any account).

Cause 1:
  1. ssm put_parameter(Name='/t/param', Value='x', Type='String')
  2. ssm add_tags_to_resource(ResourceType='Parameter', ResourceId='/t/param', Tags=[{'Key': f'over-{i:04d}', 'Value': 'x'} for i in range(1001)])
  -> emulator: TooManyTagsError with an empty message. AWS: ValidationException "1 validation error detected: Value at 'tags' failed to satisfy constraint: Member must have length less than or equal to 1000".
  3. Repeat step 2 with exactly 1000 tags -> AWS: ValidationException naming the 200-entry 'addedTags' bound and echoing the submitted Key=Value entries. Neither call may attach a tag (list_tags_for_resource must be unchanged).

Cause 2:
  1. ssm put_parameter(Name='/legacy/present', Value='x', Type='String')
  2. ssm describe_parameters(Filters=[{'Key':'Name','Values':['/legacy/present'] + [f'/legacy/ghost-{n:02d}' for n in range(49)]}])  # 50 values
  -> emulator: HTTP 200 with the matching parameter. AWS: HTTP 400 ValidationException "The input query conditions are invalid."
  3. Same with 51 values -> AWS: ValidationException "1 validation error detected: Value '[...]' at 'filters.1.member.values' failed to satisfy constraint: Member must have length less than or equal to 50".
  4. With botocore parameter_validation disabled, same with Values=[] -> AWS: ValidationException "1 validation error detected: Value '[]' at 'filters.1.member.values' failed to satisfy constraint: Member must have length greater than or equal to 1".

Cause 3:
  1. Register an SSM-managed node and let it report Online.
  2. ssm put_inventory(InstanceId=<id>, Items=[{'TypeName':'Custom:MyType','SchemaVersion':'1.0','CaptureTime':'2026-01-15T08:30:00Z','Content':[{'Stage':'stored'}]}])  # stores fine
  3. ssm put_inventory(InstanceId=<id>, Items=[{'TypeName':'Custom:MyType','SchemaVersion':'1.0','CaptureTime':'2026-01-15T08:30:00Z','Context':{'k'*64: 'edge'},'Content':[{'Stage':'at-limit'}]}])
  -> emulator: UnsupportedInventoryItemContextException whose message is the shape's doc prose. AWS: same code, message "Inventory item context is not supported for inventory type (Custom:MyType)."
  4. Same with a 65-character Context key -> AWS: ValidationException naming 'items.1.member.context' and the map-key constraint list. Stored entries must stay [{'Stage':'stored'}] after both refusals.

Cause 4:
  1. ssm put_parameter(Name='/dt/text', Value='plain', Type='String', DataType='text') -> succeeds, get_parameter reports DataType 'text'.
  2. ssm put_parameter(Name='/dt/over-limit', Value='plain', Type='String', DataType=('dtype'*26)[:128] + 'q')  # 129 chars
  -> emulator: HTTP 200 {'Version': 1, 'Tier': 'Standard'} and the parameter exists. AWS: HTTP 400 ValidationException "1 validation error detected: Value '<dataType>' at 'dataType' failed to satisfy constraint: Member must have length less than or equal to 128".
  3. ssm put_parameter(Name='/dt/unsupported', Value='plain', Type='String', DataType=('dtype'*26)[:128])  # 128 chars, unsupported name
  -> AWS: ValidationException "The following data type is not supported: <dataType>. (Data type names are all lowercase.)"
  4. ssm get_parameter on each refused name -> AWS: ParameterNotFound with an empty message.
