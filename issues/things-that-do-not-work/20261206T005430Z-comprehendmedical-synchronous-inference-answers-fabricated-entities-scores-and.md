Issue-Source: trace-sweep-divergence
Issue-Trace: comprehendmedical-detect-phi-note
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: comprehendmedical-detect-phi-note comprehendmedical-infer-icd10cm-conditions comprehendmedical-infer-rxnorm-medications comprehendmedical-infer-snomedct-concepts
Issue-Shape-Id: com.amazonaws.comprehendmedical#ComprehendMedical_20181030
Issue-Key: comprehendmedical|DetectPHI|2xx->2xx|$.Entities[*].Score
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.Entities[*]
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.Entities[*].Attributes[*].RelationshipScore
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.Entities[*].Attributes[*].Score
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.Entities[*].ICD10CMConcepts[*].Code
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.Entities[*].ICD10CMConcepts[*].Description
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.Entities[*].ICD10CMConcepts[*].Score
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.Entities[*].Score
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.Entities[*].Traits[*].Score
Issue-Key: comprehendmedical|InferICD10CM|2xx->2xx|$.ModelVersion
Issue-Key: comprehendmedical|InferRxNorm|2xx->2xx|$.Entities[*]
Issue-Key: comprehendmedical|InferRxNorm|2xx->2xx|$.ModelVersion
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
Issue-Commit: 1c972acc9afe55cfc249fdea009b3fa9822153fe

# ComprehendMedical synchronous inference answers fabricated entities, scores and ontology concepts (4 causes)

> _Note: this issue was identified against the code base at commit `1c972acc9afe55cfc249fdea009b3fa9822153fe`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DetectPHI

## Description
The four synchronous clinical-text inference operations of comprehendmedical now answer HTTP 200 (the open issue 20261022T000000Z-stub-text-inference-... still describes them as 501 scaffolds, so the code has drifted past that issue and that issue does NOT cover these responses). The answers are produced by the in-process rule/lexicon engine documented in services/service-com-amazonaws-comprehendmedical-comprehendmedical-20181030/src/ops/*.rs, and every one of them diverges from the recorded AWS response in the same way: the entity SET is incomplete or differently spanned, the confidence values are weights of the local lexicon rather than model probabilities, and the ontology-linked concept lists are short, differently ranked and carry different codes/descriptions. Four causes, one per operation.

Cause 1 of 4 - DetectPHI returns confidence values that are lexicon weights, not detection probabilities.
AWS: Smithy DetectPHI -> DetectPHIResponse.Entities (EntityList, required); Entity.Score is documented as "the level of confidence that Amazon Comprehend Medical has in the accuracy of the detection", a float in 0..1 produced by the PHI model, and ModelVersion (required) names the model that produced it. Recorded behavior: for the recorded note the six PHI entities are detected with the spans and categories the emulator also reports, each with a near-certain score (five of the six above 0.96).
Emulator: status 200 with the right entity spans/categories but a different Score on EVERY entity ($.Entities[0..5].Score), e.g. 0.999757707118988 recorded against 0.9359999895095825 served, and 0.9676140546798706 recorded against 0.9868896007537842 served - the served numbers are the fixed per-rule weights of the local table (0.936, 0.9756, 0.9576 recur across entities and across operations), so they do not even co-vary with the detection.
Why: a client that thresholds on Score (the documented use of the field - suppress or review low-confidence PHI) takes different decisions against the emulator than against AWS, and a redaction pipeline tuned on AWS scores either over- or under-redacts. The score is also the only field a caller can use to rank candidate detections, so ranking is wrong too.
Fix: the confidence computation of the PHI pass - the per-rule weight table in src/ops/detect_phi.rs and the shared confidence weighting it borrows from src/ops/infer_icd10_cm.rs - not the span/category matching, which agrees.
Traces: comprehendmedical-detect-phi-note#task#1.

Cause 2 of 4 - InferICD10CM drops an entity, mis-ranks ICD-10-CM concepts and reports a different ModelVersion.
AWS: Smithy InferICD10CM -> InferICD10CMResponse.Entities (ICD10CMEntityList, required), ModelVersion (String, len 1..). Each ICD10CMEntity carries Score, Traits[].Score, Attributes[].Score/RelationshipScore and ICD10CMConcepts, the ranked candidate codes with Code, Description and Score. Recorded behavior: three entities for the recorded note, each with five concept candidates in strictly descending Score order.
Emulator: status 200, but $.Entities[2] is MISSING entirely (one documented condition in the text is not reported at all), the fourth and fifth ICD-10-CM candidates of the second entity come back as different concepts ('I11.9'/'Hypertensive heart disease without heart failure' and 'I15.9' where AWS returns 'I13.0'/'Hypertensive heart and chronic kidney disease with heart failure and stage 1 through stage 4 chronic kidney disease, or unspecified chronic kidney disease' and 'I12.0'), every Score/RelationshipScore differs (e.g. entity Score 0.877546489238739 recorded vs 0.972000002861023 served; top concept 0.6960551738739014 vs 0.7775999903678894), and $.ModelVersion differs from the recorded one.
Why: a dropped entity is a missed diagnosis code in the caller's output, and wrong candidate codes past rank 2 corrupt any coding workflow that reviews the candidate list; because the concept Scores are also wrong, a caller cannot even detect the substitution by confidence. ModelVersion is the field AWS documents for tracking which model produced a batch, so a client recording it stores a version that never existed.
Fix: the ontology-linking stage of src/ops/infer_icd10_cm.rs - its entity recall (the missing third entity), its ICD-10-CM concept table and candidate ranking, and the ModelVersion constant the serializer emits.
Traces: comprehendmedical-infer-icd10cm-conditions#task#1.

Cause 3 of 4 - InferRxNorm emits a structurally different entity list with no RxNormConcepts and re-based entity Ids.
AWS: Smithy InferRxNorm -> InferRxNormResponse.Entities (RxNormEntityList, required), ModelVersion. An RxNormEntity carries Id, Text, Category, Type, Score, BeginOffset/EndOffset, Traits, Attributes[] (each with its own Id, Score and RelationshipScore) and RxNormConcepts, the ranked RxNorm candidates with Code, Description and Score. Recorded behavior: the medication entity is reported with five RxNormConcepts (e.g. '861007' / 'metformin hydrochloride 500 mg oral tablet') and entity/attribute Ids continuing the document-wide numbering (13, 14, 15, 16).
Emulator: status 200 but $.Entities[0] and $.Entities[1] do not match the recorded entities at all: the served entity has NO RxNormConcepts member, its Ids restart at 1 with attributes 2/3/4 instead of the document-wide 13/14/15/16, and all Scores/RelationshipScores differ (0.821601390838623 recorded vs 0.8399999737739563 served on the entity; 0.8617406487464905 vs 0.9660000205039978 on the dosage attribute). $.ModelVersion also differs. The spans (BeginOffset 188/EndOffset 197 and the attribute spans) are the only part that agrees.
Why: RxNormConcepts is the entire point of InferRxNorm - a client that maps a prescription to an RxNorm code gets nothing back and either crashes on the absent member or silently records no medication code. The re-based Ids additionally break the Attributes-to-entity cross-referencing that callers use to stitch dosage/route/frequency onto the drug.
Fix: src/ops/infer_rx_norm.rs - it must populate RxNormConcepts from an RxNorm concept table and allocate entity/attribute Ids from the same document-wide counter the other inference passes use, instead of per-entity.
Traces: comprehendmedical-infer-rxnorm-medications#task#1.

Cause 4 of 4 - InferSNOMEDCT returns too few entities and truncated, mis-coded SNOMED CT concept lists, plus a wrong SNOMEDCTDetails.VersionDate.
AWS: Smithy InferSNOMEDCT -> InferSNOMEDCTResponse.Entities (SNOMEDCTEntityList, required), ModelVersion, SNOMEDCTDetails and Characters. Each entity and each attribute carries SNOMEDCTConcepts, the ranked candidates with Code, Description and Score; SNOMEDCTDetails reports the edition/language/VersionDate of the terminology release used. Recorded behavior: six entities, each entity and attribute carrying five ranked concept candidates.
Emulator: status 200 with $.Entities[4] and $.Entities[5] MISSING, $.Entities[3] reported with a different Text, Type, Category, EndOffset, Traits and Attributes than the recorded entity at that position, concept lists truncated below five ($.Entities[0].Attributes[0].SNOMEDCTConcepts[4], $.Entities[2].SNOMEDCTConcepts[1..4] and $.Entities[3].SNOMEDCTConcepts[1..4] absent) and attribute concept lists emitted as empty where AWS returns candidates ($.Entities[2].Attributes[0..1].SNOMEDCTConcepts), wrong codes/descriptions past rank 1 ('237599002'/'Insulin treated type 2 diabetes mellitus (disorder)' and '422034002' served where AWS returns '258199000'/'Type 3 (qualifier value)' and '410657003'/'Type (attribute)'), every Score and RelationshipScore different, and both $.ModelVersion and $.SNOMEDCTDetails.VersionDate different from the recorded release.
Why: the caller's SNOMED CT mapping is both incomplete (two findings never reported, candidate lists shorter than the five AWS returns) and wrong (substituted concepts at ranks 2+ with mismatched descriptions), and a wrong VersionDate makes the answer untraceable to a terminology release, which is the field's documented purpose.
Fix: src/ops/infer_snomedct.rs - entity recall, the SNOMED CT concept table and its candidate ranking/truncation (including attribute-level concept linking, currently emitted empty), and the ModelVersion / SNOMEDCTDetails constants the serializer emits.
Traces: comprehendmedical-infer-snomedct-concepts#task#1.

Note on scope: these four responses are NOT covered by the open issue "ComprehendMedical's text-inference operations are still stubs" (20261022T000000Z-stub-text-inference-service-com-amazonaws-comprehendmedical-comprehendmedical-20181030.md), which records the operations as answering 501; they now answer 200 with the wrong body. The two DetectEntities/DetectEntitiesV2 stub issues are also separate and were already filed by the replay.

## Evidence
Replay of trace set simparity-wire-aws-v1 (score 81.2%, 4 divergence clusters, all service=comprehendmedical, all verdict=mismatch, expected_status 200 / actual_status 200, none owned_by an open issue, none stub_path-blocked):

1. comprehendmedical-detect-phi-note#task#1 - DetectPHI: $.Entities[0].Score expected 0.999757707118988, got 0.9359999895095825; [1] 0.999953031539917 vs 0.9813600182533264; [2] 0.999990701675415 vs 0.975600004196167; [3] 0.981614887714386 vs 0.9575999975204468; [4] 0.9972621202468872 vs 0.975600004196167; [5] 0.9676140546798706 vs 0.9868896007537842.

2. comprehendmedical-infer-icd10cm-conditions#task#1 - InferICD10CM: $.Entities[2] missing; $.Entities[1].ICD10CMConcepts[3].Code expected 'I13.0', got 'I11.9'; [3].Description expected 'Hypertensive heart and chronic kidney disease with heart failure and stage 1 through stage 4 chronic kidney disease, or unspecified chronic kidney disease', got 'Hypertensive heart disease without heart failure'; [4].Code expected 'I12.0', got 'I15.9'; $.Entities[0].Score expected 0.877546489238739, got 0.972000002861023; $.Entities[0].Attributes[0].RelationshipScore expected 0.6795811653137207, got 0.949999988079071; $.ModelVersion mismatched.

3. comprehendmedical-infer-rxnorm-medications#task#1 - InferRxNorm: $.Entities[0] mismatched - expected entity {Id 13, Score 0.821601390838623, Attributes Id 14/15/16, RxNormConcepts ['861007' metformin hydrochloride 500 mg oral tablet 0.343, '860975', '6809', '1807917', '861819']}, got {Id 1, Score 0.8399999737739563, Attributes Id 2/3/4, NO RxNormConcepts member}; $.Entities[1] and $.ModelVersion likewise mismatched.

4. comprehendmedical-infer-snomedct-concepts#task#1 - InferSNOMEDCT: $.Entities[4], $.Entities[5] missing; $.Entities[0].Attributes[0].SNOMEDCTConcepts[4] missing (expected Code '405751000' 'Diabetes type (observable entity)'); $.Entities[0].Attributes[0].SNOMEDCTConcepts[2].Code expected '258199000' ('Type 3 (qualifier value)'), got '237599002' ('Insulin treated type 2 diabetes mellitus (disorder)'); [3].Code expected '410657003' ('Type (attribute)'), got '422034002'; $.Entities[2].Attributes[0..1].SNOMEDCTConcepts, $.Entities[2].SNOMEDCTConcepts[1..4], $.Entities[3].SNOMEDCTConcepts[1..4] mismatched/absent; $.Entities[3].Text/Type/Category/EndOffset/Traits/Attributes mismatched; $.ModelVersion and $.SNOMEDCTDetails.VersionDate mismatched.

Model grounding (smithy_query query="operation", model_path=services/service-com-amazonaws-comprehendmedical-comprehendmedical-20181030/smithy-model/com-amazonaws-comprehendmedical-comprehendmedical-20181030.json): DetectPHI output Entities (EntityList, required) + ModelVersion (required); InferICD10CM output Entities (ICD10CMEntityList, required) + ModelVersion; InferRxNorm output Entities (RxNormEntityList, required) + ModelVersion; InferSNOMEDCT output Entities (SNOMEDCTEntityList, required) + ModelVersion + SNOMEDCTDetails + Characters.

Source: the four handlers under services/service-com-amazonaws-comprehendmedical-comprehendmedical-20181030/src/ops/ (detect_phi.rs, infer_icd10_cm.rs, infer_rx_norm.rs, infer_snomedct.rs) now declare themselves IMPLEMENTED over a rule/lexicon engine; detect_phi.rs documents that it reuses infer_icd10_cm.rs's tokenizer, spans, lexicon matching and confidence weights, which is why the same fixed weights recur across operations.

## Steps to Reproduce
1. git clone the repo, build and boot the emulator, point an AWS SDK/CLI comprehendmedical client at its data listener.
2. Replay fixture comprehendmedical-detect-phi-note, step task#1 (DetectPHI on the recorded clinical note): response is 200 but every Entities[].Score differs from the recorded AWS value.
3. Replay comprehendmedical-infer-icd10cm-conditions, step task#1 (InferICD10CM): 200 with only two of the three recorded entities, substituted ICD-10-CM candidates at ranks 4-5 and a different ModelVersion.
4. Replay comprehendmedical-infer-rxnorm-medications, step task#1 (InferRxNorm): 200 with entities that carry no RxNormConcepts member and Ids re-based to 1.
5. Replay comprehendmedical-infer-snomedct-concepts, step task#1 (InferSNOMEDCT): 200 with four of six entities, concept lists shorter than five, substituted codes/descriptions and a different SNOMEDCTDetails.VersionDate.
6. Diff each response against the fixture's recorded response body; or re-run replay_wire_corpus and observe the four comprehendmedical mismatch clusters.
