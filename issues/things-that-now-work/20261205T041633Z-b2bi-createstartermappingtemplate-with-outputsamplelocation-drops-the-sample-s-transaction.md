Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: b2bi.create-starter-mapping-template-with-output-sample
Issue-Shape-Id: com.amazonaws.b2bi#B2BI
Issue-Key: b2bi.create-starter-mapping-template-with-output-sample|_assert_template_derived_from_sample#8|AssertionError|assert beg_segment["BEG_03"] == "PLACEHOLDER: PO123456", (
Issue-Commit: cfe54784acb55b15b8dc821407c3322100132bf2

# CreateStarterMappingTemplate with outputSampleLocation drops the sample's transaction-body values: body elements are a bare "PLACEHOLDER" instead of "PLACEHOLDER: <sample value>"

> _Note: this issue was identified against the code base at commit `cfe54784acb55b15b8dc821407c3322100132bf2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStarterMappingTemplate

## Description
One root cause.

Cause 1 of 1: when `outputSampleLocation` names a sample EDI document, the emulator reads only the X12 ENVELOPE values out of that sample and leaves every element of every segment INSIDE the transaction set as the bare token `PLACEHOLDER`, so nothing the sample holds in the transaction body reaches the generated template. Failing check: b2bi.create-starter-mapping-template-with-output-sample.

AWS:      Smithy: CreateStarterMappingTemplate input `outputSampleLocation` -> S3Location, documented "Specify the location of the sample EDI file that is used to generate the mapping template."; `mappingType` (required, enum MappingType), `templateDetails` (required, TemplateDetails); output `mappingTemplate` (required, String); modelled errors AccessDeniedException 403, ResourceNotFoundException 404, ValidationException 400, InternalServerException 500. The model does not state the TEXT a generated placeholder carries, so for that: recorded behavior only. The recording shows the whole point of passing a sample — the starter template is derived FROM the sample, not merely envelope-stamped by it. Its envelope elements carry the sample's values verbatim (ISA_06_SenderId = the sample's ISA06, ISA_13_InterchangeControlNumber = the sample's ISA13), and each element of a segment inside the transaction that the sample fills carries a placeholder that SURFACES the sample's value for that element: the fixed text is `PLACEHOLDER: ` and the variable part is the value the sample document holds at that segment/element position (for the recorded 850 sample, BEG_03 and PO1_09 of the sample's BEG and PO1 segments). TestMapping run over that same template reproduces the same document, so the sample-derived placeholders must survive into `mappedFileContent` as well.

Emulator: the body placeholders are generated value-free. services/service-com-amazonaws-b2bi-b2bi/src/ops/create_starter_mapping_template.rs defines `pub const PLACEHOLDER: &str = "PLACEHOLDER"` and `fn placeholder() -> Node { Node::Text(PLACEHOLDER.to_string()) }`, and `fn fill_from_sample(document, sample, levels)` walks only ENVELOPE_LEVELS, documenting that "every element of every body segment stays the bare PLACEHOLDER its table asks for, however many of those positions the sample fills". Replay: the template's BEG segment came back with BEG_03 == 'PLACEHOLDER' where the sample-derived value was required, i.e. the sample's element value is absent from the token.

Why:     a client passes a sample precisely so the starter template is pre-wired to that document: the sample value next to each placeholder is what tells the integrator which business field of its own payload belongs in that position (purchase-order number at BEG_03, buyer/vendor item id at PO1_09). With every body element reduced to one indistinguishable word, a caller cannot tell the placeholders apart, any tooling that greps `PLACEHOLDER: ` to pair template slots with sample values finds nothing, and the sample argument is effectively ignored — a template generated with a sample is byte-identical to one generated without it below the envelope.

Fix:      the CreateStarterMappingTemplate handler's sample-derived template construction (the body-segment generation and `fill_from_sample` in services/service-com-amazonaws-b2bi-b2bi/src/ops/create_starter_mapping_template.rs): the sample's parsed segments must be carried into the transaction body, and a body element the sample fills must render as the `PLACEHOLDER: ` prefix followed by that element's value from the sample rather than the bare constant. The same document must come back out of TestMapping's `mappedFileContent` for that template.

Traces:   b2bi.create-starter-mapping-template-with-output-sample (mismatch) — CreateStarterMappingTemplate(mappingType=JSONATA, templateDetails.x12={transactionSet=X12_850, version=VERSION_4010}, outputSampleLocation=an S3 object holding a sample 850 interchange); assertion `beg_segment["BEG_03"] == "PLACEHOLDER: <sample PO number>"` got 'PLACEHOLDER'. The check goes on to assert the same for the PO1 line-item element (PO1_09 under the PO1-8000_loop) and to re-assert the whole document out of TestMapping, which this same cause blocks.

## Evidence
Check b2bi.create-starter-mapping-template-with-output-sample [mismatch]:
  AssertionError: expected the PO number from the sample surfaced as a placeholder, got 'PLACEHOLDER'
  at check_b2bi_create_starter_mapping_template_with_output_sample.py line 67
  assert beg_segment["BEG_03"] == "PLACEHOLDER: PO123456"

Expected (recorded AWS): a transaction-body element the sample fills renders as the fixed text "PLACEHOLDER: " followed by the value the sample document holds at that element position (here the sample's BEG03 purchase-order number; likewise PO1_09 for the sample's line-item id). Envelope elements carry the sample's values verbatim and did match (ISA_06_SenderId, ISA_13_InterchangeControlNumber).
Actual (emulator): every body element is the bare constant "PLACEHOLDER" with no sample value, for both the JSONATA template and TestMapping's mappedFileContent.

Source of the behavior: services/service-com-amazonaws-b2bi-b2bi/src/ops/create_starter_mapping_template.rs — `pub const PLACEHOLDER: &str = "PLACEHOLDER"` (line 258), `fn placeholder()` (line ~845), `fn fill_from_sample()` (line ~1324) restricted to ENVELOPE_LEVELS.

Values above (PO123456, WIDGET-A, SENDER, 000000001) are the recorded sample's values filling the template, not part of the requirement.

## Steps to Reproduce
1. Create an S3 bucket in the emulator and PutObject a sample X12 850 interchange (ISA/GS/ST/BEG/N1/PO1/SE/GE/IEA) whose BEG03 holds a purchase-order number and whose PO1 segment holds a vendor item id.
2. Call b2bi CreateStarterMappingTemplate with mappingType="JSONATA", templateDetails={"x12": {"transactionSet": "X12_850", "version": "VERSION_4010"}}, outputSampleLocation={bucketName, key of that object}.
3. json.loads the returned mappingTemplate and read interchanges[0].functional_groups[0].transactions[0].segments — find the segment carrying BEG_03.
4. Observe BEG_03 == "PLACEHOLDER" instead of "PLACEHOLDER: <the sample's BEG03 value>"; same for the PO1 line-item element PO1_09.
5. Call TestMapping(fileFormat="JSON", inputFileContent="{}", mappingTemplate=<that template>) and observe mappedFileContent carries the same value-free placeholders.
