Issue-Source: trace-sweep-divergence
Issue-Trace: comprehendmedical-infer-rxnorm-medications
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: comprehendmedical-infer-rxnorm-medications comprehendmedical-infer-icd10cm-conditions comprehendmedical-infer-snomedct-concepts comprehendmedical-detect-phi-note
Issue-Shape-Id: com.amazonaws.comprehendmedical#ComprehendMedical_20181030
Issue-Key: comprehendmedical|InferRxNorm|2xx->2xx|$.Entities[*]
Issue-Key: comprehendmedical|InferRxNorm|2xx->2xx|$.ModelVersion
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.Entities[*]
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.Entities[*].Attributes[*].RelationshipScore
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.Entities[*].Attributes[*].Score
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.Entities[*].ICD10CMConcepts[*].Code
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.Entities[*].ICD10CMConcepts[*].Description
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.Entities[*].ICD10CMConcepts[*].Score
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.Entities[*].Score
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.Entities[*].Traits[*].Score
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.ModelVersion
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*]
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].Attributes[*]
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].Attributes[*].RelationshipScore
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].Attributes[*].SNOMEDCTConcepts
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].Attributes[*].SNOMEDCTConcepts[*]
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].Attributes[*].SNOMEDCTConcepts[*].Code
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].Attributes[*].SNOMEDCTConcepts[*].Description
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].Attributes[*].SNOMEDCTConcepts[*].Score
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].Attributes[*].Score
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].Category
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].EndOffset
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].SNOMEDCTConcepts[*]
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].SNOMEDCTConcepts[*].Code
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].SNOMEDCTConcepts[*].Description
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].SNOMEDCTConcepts[*].Score
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].Score
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].Text
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].Traits[*]
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].Traits[*].Score
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.Entities[*].Type
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.ModelVersion
Issue-Key: comprehendmedical|InferSNOMEDCT|2xx->2xx|$.SNOMEDCTDetails.VersionDate
Issue-Key: comprehendmedical|DetectPHI|2xx->2xx|$.Entities[*].Score
Issue-Commit: 018e003d652017986d0cb289c60a0ab4e5ad2628

# comprehendmedical in-process inference engine diverges from the recorded answers: confidence scores, ontology concept candidates, dropped entities and version strings (4 causes)

> _Note: this issue was identified against the code base at commit `018e003d652017986d0cb289c60a0ab4e5ad2628`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
InferRxNorm

## Description
The four synchronous text-inference operations now answer HTTP 200 from an in-process rule/lexicon engine (services/service-com-amazonaws-comprehendmedical-comprehendmedical-20181030/src/ops/infer_icd10_cm.rs and its three siblings) instead of the 501 the open issue `20261022T000000Z-stub-text-inference-service-com-amazonaws-comprehendmedical-comprehendmedical-20181030.md` describes. That open issue therefore does NOT cover any of the causes below: it records the operations as unimplemented scaffolds, while every cause here is a wrong 200-response body served by the implementation that replaced them. Each replayed fixture matched on status (200) and on the response envelope, and diverged inside the entity payload. 4 causes, all in this service.

=== Cause 1 of 4: InferRxNorm serves a different medication entity set, entity id numbering and RxNorm candidate list (fixture comprehendmedical-infer-rxnorm-medications, step task#1) ===
AWS: Smithy: InferRxNorm -> Entities (RxNormEntityList, required), ModelVersion (String, len 1..); RxNormEntity$Id is "the numeric identifier for the entity. This is a monotonically increasing id unique within this response rather than a global unique identifier"; RxNormEntity$RxNormConcepts is "the RxNorm concepts that the entity could refer to, along with a score indicating the likelihood of the match"; RxNormConcept$Code is the "RxNorm concept ID, also known as the RxCUI"; RxNormConcept$Score is the confidence "that the entity is accurately linked to the reported RxNorm concept". Recorded behavior for the replayed clinical note: the medication mention is reported once with its attributes (DOSAGE / ROUTE_OR_MODE / FREQUENCY) attached, the entity and its attributes carry ids drawn from one monotonic per-response counter that does NOT restart at 1 for the first reported medication, every concept candidate is a real RxCUI whose Description is the RxNorm concept name, and the candidate list is ranked by a steeply decaying Score (top candidate an order of magnitude above the fifth). Hypothesis: AWS allocates the ids from the whole underlying detection pass over the note, so the first medication entity of a long note is not id 1.
Emulator: for the same text it serves an entity whose whole structure differs from the recorded one ($.Entities[0] and $.Entities[1] both report as mismatched wholesale), renumbers the entity and its attributes from the fixed start of its own counter, fills Score / RelationshipScore from the engine's fixed weight constants (so unrelated detections repeat identical floats), serves a different ranked RxNormConcepts list, and reports ModelVersion from a hardcoded per-family constant.
Why: a client that reads the returned RxCUI to post a normalized medication, or that joins the attribute ids back to their parent entity id, gets codes and linkage that do not correspond to what AWS would return for the same note; a client that thresholds on the candidate Score picks a different concept.
Fix: the InferRxNorm handler's medication lexicon / concept tables and its confidence-weight constants, plus the shared scoring helpers it imports from the ICD-10-CM pass, and the per-family ModelVersion constant.
Traces: comprehendmedical-infer-rxnorm-medications#task#1 (replay detail: "$.Entities[0]: missing (expected {...'Id': 13, 'RxNormConcepts': [{'Code': '861007', ...'Score': 0.343...}, ...], 'Score': 0.8216...}, got {'Id': 1, ...'Score': 0.8399999737739563, 'Attributes': [{'Type': 'DOSAGE', 'Score': 0.9660000205039978, 'RelationshipScore': 0.949999988079071, 'Id': 2, ...}]})"; divergence keys $.Entities[0], $.Entities[1], $.ModelVersion). Code: src/ops/infer_rx_norm.rs (const MODEL_VERSION at line 129, lexicon/concept tables below it).

=== Cause 2 of 4: InferICD10CM serves wrong ICD-10-CM candidate codes/descriptions and drops a detected entity (fixture comprehendmedical-infer-icd10cm-conditions, step task#1) ===
AWS: Smithy: InferICD10CM -> Entities (ICD10CMEntityList, required); ICD10CMConcept$Code is "the ICD-10-CM code that identifies the concept found in the knowledge base from the Centers for Disease Control" and ICD10CMConcept$Description is "the long description of the ICD-10-CM code in the ontology"; ICD10CMEntity$Score, $Traits[].Score and ICD10CMAttribute$Score / $RelationshipScore are model confidences. Recorded behavior: every detected medical condition in the note is reported, each with up to five ICD-10-CM candidates ranked by descending Score, and the candidate codes are the ontology rows that actually match the mention - for a hypertension mention the lower-ranked candidates are the combined hypertensive-heart-and-chronic-kidney-disease rows (I13.0 "Hypertensive heart and chronic kidney disease with heart failure and stage 1 through stage 4 chronic kidney disease, or unspecified chronic kidney disease", I12.0) with their own Descriptions.
Emulator: the third detected entity is absent from the response altogether ($.Entities[2] reported missing), and the candidate lists that are served carry different codes and the descriptions of those other codes (I11.9 "Hypertensive heart disease without heart failure" and I15.9 where the ontology match is I13.0 / I12.0), with every Score, Traits[].Score, Attribute Score and RelationshipScore taken from the engine's fixed weights rather than per-detection confidence (e.g. entity Score 0.972000002861023 equal to its own trait score; candidate scores decaying far more slowly than the recorded ranking). ModelVersion again diverges.
Why: a client using InferICD10CM to code a note bills or files the wrong ICD-10-CM code, and a condition AWS reports is silently missing from the entity list, so a downstream completeness check passes on an incomplete coding.
Fix: the InferICD10CM handler's condition lexicon and ICD-10-CM concept table (candidate selection and ranking), its entity-admission rule (the dropped third entity), the shared span/term confidence weights, and the ModelVersion constant.
Traces: comprehendmedical-infer-icd10cm-conditions#task#1 (replay detail: "$.Entities[1].ICD10CMConcepts[3].Code: value_mismatch (expected 'I13.0', got 'I11.9')", "$.Entities[1].ICD10CMConcepts[4].Code: value_mismatch (expected 'I12.0', got 'I15.9')", "$.Entities[0].Score: value_mismatch (expected 0.877546489238739, got 0.972000002861023)", plus divergence keys $.Entities[2] and $.ModelVersion). Code: src/ops/infer_icd10_cm.rs (shared tokenizer, candidate_scores / span_confidence / term_confidence and the WEIGHT_* constants).

=== Cause 3 of 4: InferSNOMEDCT serves wrong SNOMED CT candidates, truncates candidate lists, mis-reports one entity and omits two, and reports a hardcoded ontology VersionDate (fixture comprehendmedical-infer-snomedct-concepts, step task#1) ===
AWS: Smithy: InferSNOMEDCT -> Entities (SNOMEDCTEntityList, required), SNOMEDCTDetails, Characters, ModelVersion; SNOMEDCTConcept$Code is "the numeric ID for the SNOMED-CT concept", $Description "the description of the SNOMED-CT concept", $Score the confidence "that the entity should be linked to the identified SNOMED-CT concept"; SNOMEDCTDetails$VersionDate is "the version date of the SNOMED-CT ontology used" (with Edition US and Language en). Recorded behavior: each entity and each attribute carries its full ranked candidate list (five candidates where the ontology offers five), the candidate codes/descriptions are the SNOMED CT rows matching the mention including qualifier-value and observable-entity rows ('258199000' "Type 3 (qualifier value)", '410657003' "Type (attribute)", '405751000' "Diabetes type (observable entity)", '422014003' "Disorder due to type 2 diabetes mellitus (disorder)"), every detected entity is present, and VersionDate is the date of the ontology release the service actually linked against.
Emulator: substitutes different concept rows for the lower-ranked candidates (serving e.g. '237599002' "Insulin treated type 2 diabetes mellitus (disorder)" and '422034002' "Diabetic retinopathy associated with type 2 diabetes mellitus (disorder)" where the recorded rows are the qualifier/attribute concepts), truncates a candidate list short of the recorded fifth candidate ($.Entities[0].Attributes[0].SNOMEDCTConcepts[4] missing), reports the fourth entity as a different concept entirely (its Category, Type, Text, EndOffset, Traits, Attributes and whole candidate list diverge), omits the fifth and sixth entities ($.Entities[4], $.Entities[5] missing), fills every Score/RelationshipScore from fixed weights, and reports SNOMEDCTDetails.VersionDate and ModelVersion from compile-time constants rather than from the ontology/model it linked against.
Why: a client linking clinical text to SNOMED CT stores concept ids for the wrong concepts, sees fewer entities than AWS reports, and - because VersionDate is a constant - cannot tell which ontology release the codes came from, so a release-pinning or audit path that keys on it is wrong.
Fix: the InferSNOMEDCT handler's lexicon and SNOMED CT concept table (candidate selection, ranking and list length), its entity-admission rule (the two omitted and one mis-typed entity), the shared confidence weights, and the SNOMEDCTDetails/ModelVersion reporting.
Traces: comprehendmedical-infer-snomedct-concepts#task#1 (replay detail: "$.Entities[0].Attributes[0].SNOMEDCTConcepts[2].Code: value_mismatch (expected '258199000', got '237599002')", "$.Entities[0].Attributes[0].SNOMEDCTConcepts[4]: missing (expected {'Code': '405751000', 'Description': 'Diabetes type (observable entity)', ...}, got None)", plus divergence keys $.Entities[3].Category/.Type/.Text, $.Entities[4], $.Entities[5], $.ModelVersion and $.SNOMEDCTDetails.VersionDate). Code: src/ops/infer_snomedct.rs lines 135-142 (const MODEL_VERSION = "1.1.0", DETAILS_EDITION/DETAILS_LANGUAGE/DETAILS_VERSION_DATE = "2021-09-01").

=== Cause 4 of 4: DetectPHI reports entity confidence from fixed evidence-class weights, not per-detection confidence (fixture comprehendmedical-detect-phi-note, step task#1) ===
AWS: Smithy: DetectPHI -> Entities (EntityList, required), ModelVersion (required); Entity$Score is "the level of confidence that Amazon Comprehend Medical has in the accuracy of the detection". Recorded behavior: for the replayed note every PHI span is detected with the same Text, Type, BeginOffset and EndOffset the emulator reports - only the confidence diverges - and each detection carries its own distinct, very high confidence (recorded values sit in the ~0.9676..0.99999 band and differ per entity, so no two detections share a score by construction).
Emulator: serves a small set of values computed from the handler's fixed evidence-class weights, so distinct detections repeat the same float (two of the six entities both report 0.975600004196167) and several sit well below the recorded confidence (0.9359999895095825 against a recorded 0.999757707118988). The score is a function of WHICH rule placed the span, not of the detection.
Why: PHI redaction pipelines gate on Score (redact above a threshold, route the rest to human review). Against this emulator a span AWS reports at 0.9998 is served at 0.936, so a client's threshold sends to review what production would have auto-redacted, and the repeated identical scores make the confidence unusable for ranking.
Fix: the DetectPHI handler's confidence model - the Evidence-class weight table and the span/term confidence helpers it imports from the ICD-10-CM pass - so a detection's Score is derived from that detection rather than from a per-rule constant.
Traces: comprehendmedical-detect-phi-note#task#1 (replay detail: "$.Entities[0].Score: value_mismatch (expected 0.999757707118988, got 0.9359999895095825)" and five more Score-only mismatches; no other member of any entity diverged). Code: src/ops/detect_phi.rs lines 155-180 (enum Evidence and its confidence impl) and the WEIGHT_CUE / WEIGHT_PATTERN constants it imports from src/ops/infer_icd10_cm.rs.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: 32 steps, 16 passed, 16 mismatched, 4 divergence clusters - all four in service `comprehendmedical`, all with expected_status 200 and actual_status 200, verdict `mismatch`, stub_path empty and owned_by empty (so none is covered by an existing issue or an unimplemented-operation stub).

Cause 1 - comprehendmedical-infer-rxnorm-medications#task#1, InferRxNorm:
  expected 200 / actual 200; keys $.Entities[0], $.Entities[1], $.ModelVersion
  expected $.Entities[0] = {'Id': 13, 'BeginOffset': 188, 'EndOffset': 197, 'Text': 'metformin', 'Category': 'MEDICATION', 'Type': 'GENERIC_NAME', 'Score': 0.821601390838623, 'Attributes': [{'Id': 14, 'Type': 'DOSAGE', 'Score': 0.8617406487464905, 'RelationshipScore': 0.8813977241516113, ...}, {'Id': 15, 'Type': 'ROUTE_OR_MODE', ...}, {'Id': 16, 'Type': 'FREQUENCY', ...}], 'RxNormConcepts': [{'Code': '861007', 'Description': 'metformin hydrochloride 500 mg oral tablet', 'Score': 0.3430459499359131}, {'Code': '860975', ... 0.027012230828404427}, {'Code': '6809', 'Description': 'metformin', 'Score': 0.01818265020847321}, {'Code': '1807917', ... 0.007255574688315392}, {'Code': '861819', ... 0.005996042862534523}]}
  actual   $.Entities[0] = {'Id': 1, 'Text': 'metformin', 'Category': 'MEDICATION', 'Type': 'GENERIC_NAME', 'Score': 0.8399999737739563, 'BeginOffset': 188, 'EndOffset': 197, 'Attributes': [{'Type': 'DOSAGE', 'Score': 0.9660000205039978, 'RelationshipScore': 0.949999988079071, 'Id': 2, ...}, {'Type': 'ROUTE_OR_MODE', 'Score': 0.8999999761581421, 'RelationshipScore': 0.7899999618530273, 'Id': 3, ...}, {'Type': 'FREQUENCY', 'Score': 0.9359999895095825, 'RelationshipScore': 0.7099999785423279, 'Id': 4, ...}]}

Cause 2 - comprehendmedical-infer-icd10cm-conditions#task#1, InferICD10CM:
  expected 200 / actual 200; 22 diverging keys including $.Entities[2] (missing entirely) and $.ModelVersion
  $.Entities[1].ICD10CMConcepts[3].Code: expected 'I13.0', got 'I11.9'
  $.Entities[1].ICD10CMConcepts[3].Description: expected 'Hypertensive heart and chronic kidney disease with heart failure and stage 1 through stage 4 chronic kidney disease, or unspecified chronic kidney disease', got 'Hypertensive heart disease without heart failure'
  $.Entities[1].ICD10CMConcepts[4].Code: expected 'I12.0', got 'I15.9'
  $.Entities[0].Score: expected 0.877546489238739, got 0.972000002861023
  $.Entities[0].Traits[0].Score: expected 0.8530592322349548, got 0.972000002861023 (emulator repeats the entity score)
  $.Entities[0].Attributes[0].RelationshipScore: expected 0.6795811653137207, got 0.949999988079071
  $.Entities[1].ICD10CMConcepts[0..2].Score: expected 0.6778631210327148 / 0.35152581334114075 / 0.3141968250274658, got 0.41999998688697815 / 0.1679999977350235 / 0.16463999450206757

Cause 3 - comprehendmedical-infer-snomedct-concepts#task#1, InferSNOMEDCT:
  expected 200 / actual 200; 70+ diverging keys including $.Entities[4], $.Entities[5] (both missing), $.Entities[3].Category/.Type/.Text/.EndOffset/.Attributes[0..2]/.Traits[0]/.SNOMEDCTConcepts[0..4], $.ModelVersion and $.SNOMEDCTDetails.VersionDate
  $.Entities[0].Attributes[0].SNOMEDCTConcepts[2].Code: expected '258199000' ('Type 3 (qualifier value)'), got '237599002' ('Insulin treated type 2 diabetes mellitus (disorder)')
  $.Entities[0].Attributes[0].SNOMEDCTConcepts[3].Code: expected '410657003' ('Type (attribute)'), got '422034002' ('Diabetic retinopathy associated with type 2 diabetes mellitus (disorder)')
  $.Entities[0].Attributes[0].SNOMEDCTConcepts[4]: expected {'Code': '405751000', 'Description': 'Diabetes type (observable entity)', 'Score': 0.014690077863633633}, got None
  $.Entities[0].SNOMEDCTConcepts[2].Code: expected '422014003' ('Disorder due to type 2 diabetes mellitus (disorder)'), got '237599002'
  emulator source: src/ops/infer_snomedct.rs:135-142 pins MODEL_VERSION "1.1.0", DETAILS_EDITION "US", DETAILS_LANGUAGE "en", DETAILS_VERSION_DATE "2021-09-01" as compile-time constants

Cause 4 - comprehendmedical-detect-phi-note#task#1, DetectPHI:
  expected 200 / actual 200; the ONLY diverging keys are the six entity Scores - Text, Type, BeginOffset, EndOffset and ModelVersion all matched
  $.Entities[0].Score: expected 0.999757707118988, got 0.9359999895095825
  $.Entities[1].Score: expected 0.999953031539917, got 0.9813600182533264
  $.Entities[2].Score: expected 0.999990701675415, got 0.975600004196167
  $.Entities[3].Score: expected 0.981614887714386, got 0.9575999975204468
  $.Entities[4].Score: expected 0.9972621202468872, got 0.975600004196167  <- same float as Entities[2]
  $.Entities[5].Score: expected 0.9676140546798706, got 0.9868896007537842

## Steps to Reproduce
1. Clone the repo and build/boot the emulator from this checkout (the comprehendmedical bootstrap issue is resolved; get_bootstrap_status lists service-com-amazonaws-comprehendmedical-comprehendmedical-20181030 as bootstrapped).
2. Replay the simparity-wire-aws-v1 wire corpus (replay_wire_corpus). Fixtures comprehendmedical-detect-phi-note, comprehendmedical-infer-icd10cm-conditions, comprehendmedical-infer-rxnorm-medications and comprehendmedical-infer-snomedct-concepts each answer 200 and mismatch on step task#1.
3. Or by hand, against the emulator's comprehendmedical endpoint:
   a. `aws comprehendmedical infer-rx-norm --text '<the fixture note containing "metformin 500 mg orally twice daily">'` -> the medication entity is renumbered from Id 1 (attributes 2..4), its Score/RelationshipScore are the engine's weight constants, and its RxNormConcepts list differs from the recorded ranked RxCUI candidates; ModelVersion is "1.1.0".
   b. `aws comprehendmedical infer-icd10cm --text '<the fixture conditions note>'` -> only two entities come back where the recording has three, and the hypertension entity's 4th/5th ICD-10-CM candidates are I11.9 / I15.9 instead of I13.0 / I12.0.
   c. `aws comprehendmedical infer-snomedct --text '<the fixture concepts note>'` -> four entities instead of six, the 4th entity is a different concept, one attribute candidate list is four long instead of five, and SNOMEDCTDetails.VersionDate is always "2021-09-01".
   d. `aws comprehendmedical detect-phi --text '<the fixture PHI note>'` -> every span, Type and offset matches the recording, but the Scores are drawn from the handler's evidence-class weights (two different entities report the identical 0.975600004196167) instead of per-detection confidence in the recorded ~0.9676..0.99999 band.
4. Re-replay the four fixtures above to confirm a fix; all four must pass before this issue is closed.

## Resolution

What the rule behind this report asks for is served; what it asks for beyond a rule is
recorded here as declined, so a later reader does not read this file as "the four fixtures
match".

Fixed. A trait's `Score` reports the recognition of the TRAIT, not the detection it was
read off. `ICD10CMTrait$Score` / `SNOMEDCTTrait$Score` answer "that the segment of text is
correctly recognized as a trait" where the entity beside them answers for "the accuracy of
the detection", and recognizing the trait is the further of the two claims — the segment
has to be a mention AND the kind of thing the trait names. Both ontology-linking passes
reported the entity's own confidence a second time as the confidence of the trait its
written form licenses; each now reports it one step of evidence below that detection, the
step `raised` adds, stated once in the shared clinical-text pass (`lowered`). A trait a
CUE licensed is read off the cue and was already right: a cue of this pass is one word, so
the cue weight IS what reading it off the cue's own written form answers. Pinned by
`tests/all/synchronous_inference_shape.rs`'s
`a_trait_confidence_is_read_off_the_trait_not_copied_from_the_detection`.

Declined, with the reason each cannot be derived:

* Every other `Score` / `RelationshipScore` of the four operations (causes 1-4), `DetectPHI`
  `$.Entities[*].Score` included — the per-span floats of a trained model. The spans, types,
  categories, offsets, ids, candidate ordering and list bounds agree; each confidence is read
  off the evidence that placed the span and how fully its form is written, each attribute's
  relationship off the tokens between it and its mention, and each candidate's off how well
  that candidate's own description names the form. No modelled or documented rule fixes any of
  these floats and the replay withholds the recorded ones, so the only ways to report them are
  to fit one recording or to synthesise a value out of a digest of the span.
* The MEMBERSHIP and the ORDER of a candidate list, and the entities a recording carries that
  this pass does not (`$.Entities[*]`, `ICD10CMConcepts[*].Code`/`.Description`,
  `SNOMEDCTConcepts[*].Code`/`.Description`) — the content of the CDC ICD-10-CM, NLM RxNorm and
  SNOMED CT US Edition releases and of AWS's trained entity model. The recorded order follows
  neither the published tabular order nor how well a concept's own description names the form:
  for the attribute written "type 2", description similarity ranks the disorder rows of the
  ontology above its qualifier-value and attribute rows, where the recording ranks the
  qualifier-value and attribute rows above them. Writing the recorded list into a table row
  would be a table entry fitted to one recorded input.
* `$.ModelVersion` and `$.SNOMEDCTDetails.VersionDate` — AWS's internal model release and
  ontology revision strings, which the replay withholds and no model doc determines. The
  modelled form is reported (`n.n.n`, a date, `Edition` "US" and `Language` "en"), and the same
  constant the PHI pass reports MATCHES the recording there.
* The `Id` numbering of `InferRxNorm` — `Entity$Id`/`Attribute$Id` is modelled as "a
  monotonically increasing id unique within this response rather than a global unique
  identifier", which 1..n over the spans the response reports satisfies. The report offers
  AWS's wider numbering as a "Hypothesis" about a detection pass this response does not carry.
