Issue-Source: trace-sweep-divergence
Issue-Trace: b2bi-mapping-template-and-test-mapping
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: b2bi-mapping-template-and-test-mapping
Issue-Shape-Id: com.amazonaws.b2bi#B2BI
Issue-Key: b2bi|CreateStarterMappingTemplate|2xx->2xx|$.mappingTemplate
Issue-Commit: 71b6fc1491bcc0246072282e2337190698abed0d

# CreateStarterMappingTemplate returns a JSONATA template whose transaction segments diverge from the recorded X12 850 template

> _Note: this issue was identified against the code base at commit `71b6fc1491bcc0246072282e2337190698abed0d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStarterMappingTemplate

## Description
One root cause, exercised by both CreateStarterMappingTemplate steps of the fixture (one cluster, 2 affected steps).

Cause 1 of 1: CreateStarterMappingTemplate answers HTTP 200, but the `mappingTemplate` string it returns is not the template AWS returns for the same request (X12 850 / release 4010, JSONATA, with an `outputSampleLocation` sample interchange). The comparison is of the whole output member, and the recorded template's visible leading portion — the interchange/group/transaction envelope filled from the sample, then the transaction's first two body segments `BEG_01`..`BEG_12` and `CUR_01`..`CUR_09`, each a bare `PLACEHOLDER` — agrees with what the emulator generates, so the divergence is in the REMAINDER of the transaction's `segments` list: the segments the emulator writes after CUR, and how it groups them.
Fixture b2bi-mapping-template-and-test-mapping, step task#1 (representative) and step task#2.

AWS:      Smithy: CreateStarterMappingTemplate input `mappingType` (required, enum MappingType), `templateDetails` (required, TemplateDetails union -> X12Details{transactionSet,version}), `outputSampleLocation` (S3Location); output `mappingTemplate` (required, String); modelled errors AccessDeniedException 403, ResourceNotFoundException 404, ValidationException 400, InternalServerException 500. HTTP 200 on success, awsJson-style RPC. The model does not describe the CONTENT of the generated template, so for the content: recorded behavior only. The recording requires that the returned template be the canonical B2BI EDI-as-JSON document for the requested transaction set and version: one `interchanges` entry keyed `ISA_<pos>_<Name>`, one `functional_groups` entry keyed `GS_<pos>_<Name>`, one `transactions` entry keyed `ST_<pos>_<Name>`, and that transaction's `segments` list holding one object per segment of that transaction set's X12 table with each element keyed `<SEGMENT>_<pos>` and valued with the placeholder token the caller replaces; the envelope elements the named sample fills carry the sample's values verbatim (including X12 fixed-width padding), with the recorded layout of two-space indentation, a space either side of each colon and an array opening on its own line. The fixed text of each body element is the placeholder token; the variable parts of the template are the transaction set code, the version/release code and the envelope values taken from the request and from the sample document — the recorded run's `04000`/`58401`/`000015712`/`090122` are that sample's values filling the template, not part of the requirement.

Emulator: services/service-com-amazonaws-b2bi-b2bi/src/ops/create_starter_mapping_template.rs builds the body from a FLAT table (`BODY_SEGMENTS`, `transaction_set_segments`, `body_segment`): for 850 it emits exactly twelve sibling objects — BEG, CUR, REF, PER, DTM, N1, N2, N3, N4, PO1, PID, CTT — every element a bare `PLACEHOLDER`, with no grouping of any kind and no envelope trailer. Replay: status 200 == 200, but `$.mappingTemplate` value_mismatch against the recorded template for the same request; both CreateStarterMappingTemplate steps of the fixture diverge identically.
          Hypothesis (goes beyond what the recording's visible portion states): the differing part is the detail-table grouping. This same service's X12 READER, which the handler's own doc comment says the template must describe ("the document's SHAPE is the one TestParsing answers a parsed document with"), groups an 850's repeating detail segments into ONE `segments` entry keyed `PO1-8000_loop` holding one object per occurrence, with the segments that follow an occurrence in that occurrence's own nested `segments` list and the summary segment (CTT) beside the loop — see services/service-com-amazonaws-b2bi-b2bi/src/ops/test_parsing.rs `DETAIL_LOOPS`/`DETAIL_LOOP_POSITION`/`detail_loop_key`/`transaction_body_member`, whose comments record that this grouping was read off the RECORDED canonical purchase-order document. The template generator has no such grouping, so it cannot produce a `PO1-8000_loop` entry at all, and the open behavioral issue "CreateStarterMappingTemplate with outputSampleLocation drops the sample's transaction-body values" (20261205T041633Z-b2bi-createstartermappingtemplate-with-outputsamplelocation-drops-the-sample-s-transaction) likewise records that AWS's template addresses the line-item element as `PO1_09` UNDER `PO1-8000_loop`. That open issue is about the placeholder TEXT of a sample-filled body element and does not cover this wire divergence or carry this fixture's replay key.

Why:      a client calls this operation precisely to get the skeleton it then writes JSONata (or XSLT) expressions into, and feeds the result to TestMapping / CreateTransformer / UpdateTransformer. A template whose `segments` list has a different shape than the document B2BI actually parses means every expression a caller writes against it addresses a path that does not exist in the real document: line-item mappings resolve to nothing, the transformer silently produces empty output, and the failure surfaces far from this call because the call itself answered 200 with a plausible-looking template.

Fix:      the CreateStarterMappingTemplate handler's document construction — `starter_document`, `transaction_set_segments`, `BODY_SEGMENTS` and `body_segment` in services/service-com-amazonaws-b2bi-b2bi/src/ops/create_starter_mapping_template.rs. The generated body must be the same tree this service's X12 reader builds for that transaction set (ops/test_parsing.rs `transaction_body_member`), i.e. the segment set, the segment order and the detail-loop grouping must agree between the generator and the reader, so the template describes the document it maps; the envelope fill from `outputSampleLocation` and the rendering layout already agree with the recording and must be preserved.

Traces:   b2bi-mapping-template-and-test-mapping#task#1 (mismatch, representative) and b2bi-mapping-template-and-test-mapping#task#2 — CreateStarterMappingTemplate, expected 200 / actual 200, diverging key `$.mappingTemplate`.

## Evidence
Replay cluster (service=b2bi|CreateStarterMappingTemplate|status=200->200|keys=$.mappingTemplate), verdict mismatch, 2 affected steps: b2bi-mapping-template-and-test-mapping#task#1, b2bi-mapping-template-and-test-mapping#task#2. stub_path empty, owned_by empty.

Expected (recorded AWS, leading portion as the replay reports it):
{
  "interchanges" : [ {
    "ISA_01_AuthorizationQualifier" : "00",
    "ISA_02_AuthorizationInformation" : "          ",
    "ISA_03_SecurityQualifier" : "00",
    "ISA_04_SecurityInformation" : "          ",
    "ISA_05_SenderQualifier" : "ZZ",
    "ISA_06_SenderId" : "04000          ",
    "ISA_07_ReceiverQualifier" : "ZZ",
    "ISA_08_ReceiverId" : "58401          ",
    "ISA_09_Date" : "090122",
    "ISA_10_Time" : "0519",
    "ISA_11_StandardsId" : "U",
    "ISA_12_Version" : "00401",
    "ISA_13_InterchangeControlNumber" : "000015712",
    "ISA_14_AcknowledgmentRequested" : "0",
    "ISA_15_TestIndicator" : "P",
    "functional_groups" : [ {
      "GS_01_FunctionalIdentifierCode" : "PO", ... "GS_08_Version" : "004010",
      "transactions" : [ {
        "ST_01_TransactionSetIdentifierCode" : "850",
        "ST_02_TransactionSetControlNumber" : "000001",
        "segments" : [ { "BEG_01" : "PLACEHOLDER", ... "BEG_12" : "PLACEHOLDER" }, { "CUR_01" : "PLACEHOLDER", ... "CUR_09" : "PLA...
(the replay report clips the expected value here; the clipped tail is the rest of the `segments` list)

Actual (emulator): HTTP 200 with a `mappingTemplate` whose `$.mappingTemplate` value differs from the above recorded string. The emulator's generator is flat by construction: for transaction set 850 `BODY_SEGMENTS` yields BEG(12), CUR(9), REF(4), PER(9), DTM(6), N1(6), N2(2), N3(2), N4(7), PO1(25), PID(9), CTT(7) as twelve sibling objects of `segments`, every element the bare token "PLACEHOLDER", no detail-loop entry and no envelope trailer (create_starter_mapping_template.rs: `BODY_SEGMENTS` line ~704, `transaction_set_segments` line ~831, `body_segment` line ~856, `starter_document` line ~1103).

Corroborating in-repo evidence that the recorded canonical 850 document — the document this template must describe — groups the detail table: services/service-com-amazonaws-b2bi-b2bi/src/ops/test_parsing.rs `DETAIL_LOOPS` (line ~436) maps 850 -> PO1, `DETAIL_LOOP_POSITION = 8000` / `detail_loop_key` (lines ~478-493) produce the member name `PO1-8000_loop` and its comment states this is "how the recorded canonical document of a purchase order keys its item loop", and `transaction_body_member` (line ~1114) emits that loop as one entry of `segments` with the following segments nested inside each occurrence and SUMMARY_SEGMENTS (CTT) beside it.

Values from the recorded run that are NOT requirements: the sample interchange's own element values (04000, 58401, 000015712, 090122, 0519, 11111, 22222) — they are the sample filling the envelope, not fixed text. No per-run value (request id, clock time, generated id) is involved in this divergence.

## Steps to Reproduce
1. Boot the emulator and replay fixture b2bi-mapping-template-and-test-mapping (steps task#1 and task#2).
2. Equivalently by hand: create a bucket in the emulator's S3 and PutObject the fixture's sample X12 850 interchange (ISA*00*          *00*          *ZZ*04000          *ZZ*58401          *090122*0519*U*00401*000015712*0*P*>~ / GS*PO*11111*22222*20090122*0519*000001*X*004010~ / ST*850*000001~ ... IEA~).
3. Call b2bi CreateStarterMappingTemplate with mappingType="JSONATA", templateDetails={"x12":{"transactionSet":"X12_850","version":"VERSION_4010"}}, outputSampleLocation={bucketName,key of that object}.
4. Compare the returned mappingTemplate string with the recorded one: the envelope and the BEG/CUR objects agree, the rest of interchanges[0].functional_groups[0].transactions[0].segments does not — the emulator lists PO1 and the segments after it as flat siblings of `segments` and carries no `PO1-8000_loop` entry.
5. Call b2bi TestParsing on the same sample object and note that the parsed document DOES group the item segments under `PO1-8000_loop`: the template the emulator generates therefore does not describe the document the same emulator parses.
