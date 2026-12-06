Issue-Source: trace-sweep-divergence
Issue-Trace: b2bi-mapping-template-and-test-mapping
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: b2bi-mapping-template-and-test-mapping
Issue-Shape-Id: com.amazonaws.b2bi#B2BI
Issue-Key: b2bi|CreateStarterMappingTemplate|2xx->2xx|$.mappingTemplate
Issue-Commit: 2b1a983bb85c95cd1415ef2ee329c5da959cc0b5

# b2bi CreateStarterMappingTemplate: sample-derived template rewrites the transaction body and decorates PLACEHOLDER with sample values

> _Note: this issue was identified against the code base at commit `2b1a983bb85c95cd1415ef2ee329c5da959cc0b5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStarterMappingTemplate

## Description
Cause 1 of 1: when CreateStarterMappingTemplate is called WITH `outputSampleLocation`, the emulator derives the transaction BODY of the generated starter template from the sample document and writes each body element as the token `PLACEHOLDER` followed by the sample's value, instead of emitting the requested X12 transaction set's own segment table with the bare token `PLACEHOLDER` in every body element. The X12 ENVELOPE (ISA/GS/ST elements) is filled from the sample on both AWS and the emulator and does not diverge; only the transaction body does.

AWS: Smithy (services/service-com-amazonaws-b2bi-b2bi/smithy-model/com-amazonaws-b2bi-b2bi.json) — CreateStarterMappingTemplate, input `mappingType` (MappingType: JSONATA|XSLT, required), `templateDetails` (TemplateDetails, required), `outputSampleLocation` (S3Location, optional, "Specify the location of the sample EDI file that is used to generate the mapping template"); output `mappingTemplate` (String, required); errors AccessDeniedException 403, InternalServerException 500, ResourceNotFoundException 404, ValidationException 400; HTTP 200 on success. The operation doc states "The starter template contains placeholder values which you can replace with JSONata or XSLT expressions to take data from your input file and insert it into the JSON or XML file that is used to generate the EDI." The model does not specify the template's text, so the rest is recorded behavior only: the recorded 200 response carries a JSONata (JSON) document whose `interchanges[0]` envelope elements hold the sample's values verbatim (`ISA_01_AuthorizationQualifier`, `ISA_05_SenderQualifier`, `ISA_13_InterchangeControlNumber`, `GS_01_FunctionalIdentifierCode`, `ST_01_TransactionSetIdentifierCode`, ...), while EVERY element of every segment inside `transactions[0].segments` is the single fixed, undecorated string `PLACEHOLDER` — e.g. `"BEG_01" : "PLACEHOLDER"` through `"BEG_12" : "PLACEHOLDER"`, then `"CUR_01" : "PLACEHOLDER"` onwards. The body segments and their element positions in the recording are those of the requested transaction set's X12 table (the full element count per segment), not the segments the sample happens to contain. The fixed part of a body value is the whole word `PLACEHOLDER`; it carries no element name, no expression language and no value — the variable parts of the response are only the envelope element values, which come from the sample object the request names, and the segment/element KEYS, which come from the requested transaction set and version.

Emulator: status 200 with the required `mappingTemplate` present, but `$.mappingTemplate` is a different document (replay verdict `mismatch`, `$.mappingTemplate: value_mismatch`, expected vs actual both status 200). Two deviations, both introduced by the sample path: (a) the transaction's `segments` list is REPLACED by the sample's own parsed body segments, in the sample's order/grouping, so the segments and element positions offered are the sample's rather than the transaction set table's; (b) each body element is rendered as `PLACEHOLDER` + `": "` + the sample's value at that element position instead of the bare token. The no-sample path already emits the bare token, so the two paths disagree.

Why: a client's whole use of this operation is to take the returned template, find the fields it must fill and substitute JSONata/XSLT expressions for them. Against AWS it greps for the exact string `PLACEHOLDER` and replaces it; against the emulator each body field is `PLACEHOLDER: <leftover sample text>`, so a naive substitution leaves the sample's EDI data glued into the mapping, an exact-match substitution finds nothing, and any client that validates or diffs the generated template against the transaction set's expected segment table sees segments and element positions that do not belong to the requested transaction set. A caller that feeds the template straight into TestMapping/CreateTransformer therefore maps the wrong element positions.

Fix: the sample-derivation step of the CreateStarterMappingTemplate handler. The starter document built from the requested transaction set must stand as the template BODY even when `outputSampleLocation` is given — the sample should only fill the envelope element values; the body's `segments` must not be rebuilt from the sample and a body element must stay the bare `PLACEHOLDER` token.

Traces: fixture `b2bi-mapping-template-and-test-mapping`, steps `task#1` and `task#2` (both CreateStarterMappingTemplate, same cluster `service=b2bi|CreateStarterMappingTemplate|status=200->200|keys=$.mappingTemplate`). Code sites: services/service-com-amazonaws-b2bi-b2bi/src/ops/create_starter_mapping_template.rs — `fill_from_sample` (line 1489, called at line 1752), `sampled_transaction_body`/`replace_body` (lines 1453 and 1465, invoked at line 1511), `sampled_body` (line 1433) and `sampled_placeholder` (line 1421, which appends `PLACEHOLDER_VALUE_SEPARATOR` from line 273); the correct bare token is `placeholder()` at line 860 over `transaction_body` at line 904. Note: the only other open b2bi issue (20261109T123922Z-b2bi-cloudformation-aws-b2bi-profile-transformer-capability-partnership.md) is about CloudFormation resource-type registration and does not cover this.

## Evidence
Replay cluster: fixture_id `b2bi-mapping-template-and-test-mapping`, step_key `task#1`, affected `[b2bi-mapping-template-and-test-mapping#task#1, b2bi-mapping-template-and-test-mapping#task#2]`, verdict `mismatch`, expected_status 200, actual_status 200, detail `$.mappingTemplate: value_mismatch`.

Expected (recorded AWS response, JSONATA mapping type), abridged — envelope filled from the sample, body elements the bare token:
  {"interchanges": [{"ISA_01_AuthorizationQualifier": "00", "ISA_05_SenderQualifier": "ZZ", "ISA_13_InterchangeControlNumber": "000015712", "ISA_15_TestIndicator": "P",
    "functional_groups": [{"GS_01_FunctionalIdentifierCode": "PO", "GS_08_Version": "004010",
      "transactions": [{"ST_01_TransactionSetIdentifierCode": "850", "ST_02_TransactionSetControlNumber": "000001",
        "segments": [{"BEG_01": "PLACEHOLDER", "BEG_02": "PLACEHOLDER", ... "BEG_12": "PLACEHOLDER"}, {"CUR_01": "PLACEHOLDER", ... }]}]}]}]}
(the envelope values above are this recording's sample-specific data and are NOT part of the requirement; the requirement is that an envelope element carries the sample's value for that position and that every body element is exactly the string `PLACEHOLDER`.)

Actual (emulator): same 200 status and same required member, but `$.mappingTemplate` differs — the `transactions[0].segments` list holds the SAMPLE's parsed segments and each of their elements reads `PLACEHOLDER: <sample value at that element position>` rather than `PLACEHOLDER`. Source of that string: `sampled_placeholder()` = format!("{PLACEHOLDER}{PLACEHOLDER_VALUE_SEPARATOR}{value}") with PLACEHOLDER_VALUE_SEPARATOR = ": "; source of the replaced list: `sampled_transaction_body()` + `replace_body()` inside `fill_from_sample()`.

## Steps to Reproduce
1. Replay the wire corpus: replay_wire_corpus() against the emulator built from this checkout.
2. Fixture `b2bi-mapping-template-and-test-mapping`, step `task#1` (and `task#2`): POST to the b2bi endpoint with X-Amz-Target CreateStarterMappingTemplate and a body naming `mappingType`, `templateDetails.x12` (transaction set + version) and an `outputSampleLocation` pointing at an X12 sample EDI object in the emulator's S3.
3. Compare `$.mappingTemplate` with the recorded response: the envelope matches, but every element inside `transactions[0].segments` differs — the emulator writes `PLACEHOLDER: <sample value>` over the sample's own segment list where the recording has the requested transaction set's segment table with the bare `PLACEHOLDER` in each element.
