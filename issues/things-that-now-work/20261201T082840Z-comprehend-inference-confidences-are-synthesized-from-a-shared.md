Issue-Source: trace-sweep-divergence
Issue-Trace: comprehend-batch-detect-suite
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: comprehend-batch-detect-suite comprehend-detect-entities-bytes-without-endpoint comprehend-detect-suite-single-document
Issue-Shape-Id: com.amazonaws.comprehend#Comprehend_20171127
Issue-Key: comprehend|BatchDetectEntities|2xx->2xx|$.ResultList[*].Entities[*].Score
Issue-Key: comprehend|DetectEntities|2xx->2xx|$.Entities[*].Score
Issue-Key: comprehend|DetectDominantLanguage|2xx->2xx|$.Languages[*].Score
Issue-Key: comprehend|DetectPiiEntities|2xx->2xx|$.Entities[*].Score
Issue-Key: comprehend|DetectSentiment|2xx->2xx|$.SentimentScore.Mixed
Issue-Key: comprehend|DetectSentiment|2xx->2xx|$.SentimentScore.Negative
Issue-Key: comprehend|DetectSentiment|2xx->2xx|$.SentimentScore.Neutral
Issue-Key: comprehend|DetectSentiment|2xx->2xx|$.SentimentScore.Positive
Issue-Key: comprehend|DetectSyntax|2xx->2xx|$.SyntaxTokens[*].PartOfSpeech.Score
Issue-Key: comprehend|DetectToxicContent|2xx->2xx|$.ResultList[*].Labels[*].Score
Issue-Key: comprehend|DetectToxicContent|2xx->2xx|$.ResultList[*].Toxicity
Issue-Commit: 588bdd263ec28cb545ede40f876f5879ae131af6

# Comprehend inference confidences are synthesized from a shared pool instead of computed per document (8 causes)

> _Note: this issue was identified against the code base at commit `588bdd263ec28cb545ede40f876f5879ae131af6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchDetectEntities

## Description
EIGHT net-new root causes in the comprehend crate's synchronous-inference scoring path (the shared confidence-producing layer behind both the BatchDetect* and single-document Detect* handlers). Every one of the eight steps answers HTTP 200 exactly as recorded, with no error code and no error message, and the response SHAPE is correct (ResultList/ErrorList, per-document Index, entity/token/phrase counts and - for these eight - the detection texts and offsets). The divergence is confined to confidence-valued members: every Score/SentimentScore/Toxicity member the emulator emits is produced by the response builder from a per-shape, per-type constant pool rather than computed from the detection in the document being reported on. The visible signatures are (a) values from different documents bunching into one narrow band so the within-batch/within-document ranking inverts, (b) saturation to exactly 1.0 or 0.0 where AWS always reports a value strictly inside the open interval, (c) one identical literal recurring for members AWS separates by orders of magnitude, and (d) whole score magnitudes off by one to two orders (toxicity). A fixer must close all EIGHT causes.

PRIOR ART (named, NOT covering): 20261127T063924Z-comprehend-batchdetect-confidence-scores-are-synthesized-per-shape.md is OPEN and owns ONLY task#1, task#3, task#4 and task#5 of fixture comprehend-batch-detect-suite - replay reports owned_by EMPTY for task#2 of that fixture and for all seven other steps below, so it does not cover them. The closed issues 20261127T215650Z-comprehend-inference-confidence-scores-are-drawn-from-a.md, 20261125T014337Z-comprehend-single-document-detect-confidence-scores-are-drawn.md, 20261128T214459Z-comprehend-single-document-detectsyntax-and-detecttargetedsentiment-confidences-saturate.md and 20261113T194011Z-comprehend-single-document-detect-inference-synthesizes-ladder-constant.md are RESOLVED and therefore cover nothing: the defect is live again on this commit. stub_path is empty for all eight steps, so none is blocked by an unimplemented operation.

Cause 1 of 8: BatchDetectEntities scores detected entities from the constant pool, so entities inside one document get confidences that do not track their own evidence and the per-entity ordering AWS reports is not reproduced. Fixture comprehend-batch-detect-suite, step task#2.
  AWS: Smithy: BatchDetectEntities(TextList required, CustomerInputStringList @length min 1, sensitive; LanguageCode required) -> ResultList: ListOfDetectEntitiesResult (required) + ErrorList: BatchItemErrorList (required); errors BatchSizeLimitExceededException / InvalidRequestException / TextSizeLimitExceededException / UnsupportedLanguageException (400), InternalServerException (500). Entity = {Score 'The level of confidence that Amazon Comprehend has in the accuracy of the detection', Type: EntityType, Text @length min 1, BeginOffset, EndOffset, BlockReferences}. The batch form is a fan-out, so document i's Entity[j].Score must be the value single-document DetectEntities would return for that span in that text; two entities in one document that are differently well evidenced get visibly different confidences. Recorded behavior: the two diverging entities of document 2 are separated in the recording and ordered Entities[0] < Entities[1].
  Emulator: $.ResultList[2].Entities[0].Score and $.ResultList[2].Entities[1].Score both diverge and their order flips - the entity AWS is MORE confident about comes back LOWER than its sibling, with both values landing within ~0.002 of each other. All entity Text, Type, BeginOffset and EndOffset values of this step match, isolating the fault to the scorer.
  Why: entity-extraction clients threshold Score to drop low-confidence detections and rank by Score to pick the entity to act on ('the most confident ORGANIZATION in this document'). A confidence that does not come from the detection makes the threshold cut different entities and makes 'most confident entity' a different entity on the emulator than on AWS, for identical input.
  Fix: the BatchDetectEntities handler's entity scorer in the comprehend crate - compute each Entity.Score from that entity's own span in that document via the same detection path single-document DetectEntities uses, instead of filling the member from a shape/type-keyed table in the response serializer.
  Traces: comprehend-batch-detect-suite#task#2.

Cause 2 of 8: DetectEntities on the plain-text path (no custom endpoint) returns entity confidences from the pool, including one entity pulled from near-certainty down to a middling value. Fixture comprehend-detect-entities-bytes-without-endpoint, step task#1 (same cause recurs at task#3 of that fixture).
  AWS: Smithy: DetectEntities(Text sensitive, LanguageCode, EndpointArn, Bytes, DocumentReaderConfig) -> Entities: ListOfEntities (+ DocumentMetadata/DocumentType/Blocks/Errors for semi-structured input); errors InvalidRequestException / TextSizeLimitExceededException / UnsupportedLanguageException (400), InternalServerException (500). Entity.Score is the model's confidence in that one detection; AWS reports a distinct value per entity and never a value shared with an unrelated detection.
  Emulator: all three $.Entities[*].Score diverge. Two are shifted while the third is returned far below the recording (the recording reports that entity as near-certain; the emulator reports it as only moderately likely), so the document's confidence profile is reshaped: an entity AWS would keep above any reasonable threshold drops below one.
  Why: a client filtering on Score ('only act on entities above 0.9') silently loses an entity AWS returns as near-certain, and a client logging confidences for review sees a profile that does not correspond to the text it submitted.
  Fix: the DetectEntities handler's entity scorer (the shared single-document scoring path) - derive each Score from the detected span, not from a per-type constant.
  Traces: comprehend-detect-entities-bytes-without-endpoint#task#1, comprehend-detect-entities-bytes-without-endpoint#task#3.

Cause 3 of 8: DetectDominantLanguage returns a language confidence that is not computed from the text. Fixture comprehend-detect-suite-single-document, step task#1.
  AWS: Smithy: DetectDominantLanguage(Text required, sensitive) -> Languages: ListOfDominantLanguages; errors InvalidRequestException / TextSizeLimitExceededException (400), InternalServerException (500). DominantLanguage = {LanguageCode (RFC 5646), Score 'The level of confidence that Amazon Comprehend has in the accuracy of the detection'}. The score must reflect how much evidence the submitted text gives for the reported language, so different texts of the same language come back at different confidences.
  Emulator: $.Languages[0].Score diverges while LanguageCode matches - the detector's confidence is replaced by a pool value, so the emulator reports a different amount of certainty than AWS for the same text.
  Why: language-routing clients gate on Languages[0].Score ('translate automatically above the threshold, otherwise queue for human review'). A pool-sourced confidence moves documents to the wrong branch and makes the confidence meaningless as a comparison between documents.
  Fix: the DetectDominantLanguage handler's language scorer - one confidence computed from the submitted text.
  Traces: comprehend-detect-suite-single-document#task#1.

Cause 4 of 8: single-document DetectEntities reshapes the whole per-entity confidence profile, saturating some entities and cutting others to roughly 0.81-0.83 where AWS reports near-certainty. Fixture comprehend-detect-suite-single-document, step task#2.
  AWS: Smithy: DetectEntities as in cause 2; Entity.Score is per-detection confidence, and an entity AWS reports at 1.0 or at ~0.99 is a different detection quality from one it reports in the 0.8 range.
  Emulator: all six $.Entities[*].Score diverge, in both directions: the entity AWS reports at exactly 1.0 comes back below it, two entities AWS reports as near-certain come back in the low 0.8s, and an entity AWS reports lower comes back higher - the ranking of the document's entities is not preserved.
  Why: any client that keeps 'high confidence' entities and reviews the rest gets a different partition of the same document, and a client comparing an entity's confidence between runs or documents cannot, because the value is a property of the emulator's table rather than of the detection.
  Fix: the shared single-document entity scorer (same component as cause 2) - per-detection confidence from the span.
  Traces: comprehend-detect-suite-single-document#task#2.

Cause 5 of 8: DetectPiiEntities scores PII detections from the pool, flattening the separation AWS reports between a near-certain and a weaker PII hit. Fixture comprehend-detect-suite-single-document, step task#4.
  AWS: Smithy: DetectPiiEntities(Text required sensitive, LanguageCode required) -> Entities: ListOfPiiEntities; errors InvalidRequestException / TextSizeLimitExceededException / UnsupportedLanguageException (400), InternalServerException (500). PiiEntity = {Score 'The level of confidence that Amazon Comprehend has in the accuracy of the detection', Type: PiiEntityType, BeginOffset, EndOffset}.
  Emulator: all three $.Entities[*].Score diverge; the detection AWS reports materially lower than its siblings is returned at essentially the same near-1.0 value as them, and the two near-certain ones are pulled down - so the three values collapse into one band and the ordering changes. Types and offsets of this step match.
  Why: PII redaction pipelines are built on this score: 'redact above 0.95, flag for review below'. Returning a pool value makes the emulator redact spans AWS would only flag and vice versa - a correctness-relevant difference for the exact use case the operation exists for.
  Fix: the DetectPiiEntities handler's PII scorer - confidence per detected PII span.
  Traces: comprehend-detect-suite-single-document#task#4.

Cause 6 of 8: DetectSentiment returns a SentimentScore distribution that is not the document's - the dominant member is diluted, mass leaks into the wrong members, and Mixed is hard-zeroed. Fixture comprehend-detect-suite-single-document, step task#5.
  AWS: Smithy: DetectSentiment(Text required sensitive, LanguageCode required) -> Sentiment: SentimentType + SentimentScore{Positive, Negative, Neutral, Mixed}, each member documented 'The level of confidence that Amazon Comprehend has in the accuracy of its detection of the <SENTIMENT> sentiment'. The four members form ONE normalised distribution concentrated on the reported Sentiment, with residual members at small but mutually distinct NON-ZERO magnitudes spanning several orders.
  Emulator: all four members diverge. The dominant Neutral member is diluted by ~0.06 while roughly eight times the recorded mass appears in Positive, and Mixed is returned as exactly 0.0 where the recording has a small non-zero confidence. An exact 0.0 for a sentiment member is the table's signature, not a computed distribution.
  Why: clients branch on the whole distribution, not only on Sentiment ('ambiguous if a second sentiment exceeds 0.05', 'confident only above 0.99', or log-scale comparison of residuals). Diluting the dominant member flips a decisive verdict to ambiguous, and zeroing a residual makes any residual comparison meaningless and makes unrelated documents compare as identical.
  Fix: the DetectSentiment handler's sentiment scorer - one normalised distribution computed from the text, concentrated on the reported Sentiment, with distinct non-zero residual members and no floor/zero literals.
  Traces: comprehend-detect-suite-single-document#task#5.

Cause 7 of 8: DetectSyntax pins PartOfSpeech.Score to the literal 1.0 (and to a second shared near-1.0 literal), discarding the tagger's per-token residual uncertainty. Fixture comprehend-detect-suite-single-document, step task#6.
  AWS: Smithy: DetectSyntax(Text required sensitive, LanguageCode: SyntaxLanguageCode required) -> SyntaxTokens: ListOfSyntaxTokens. SyntaxToken = {TokenId, Text, BeginOffset, EndOffset, PartOfSpeech: PartOfSpeechTag}; PartOfSpeechTag = {Tag: PartOfSpeechTagType (ADJ, ADP, ADV, AUX, CONJ, CCONJ, DET, INTJ, NOUN, NUM, O, PART, PRON, PROPN, PUNCT, SCONJ, SYM, VERB), Score 'The confidence that Amazon Comprehend has that the part of speech was correctly identified'}. The tagger reports a residual per token: its most certain tags come back just below 1.0 and differ between tokens.
  Emulator: nineteen tokens' $.SyntaxTokens[*].PartOfSpeech.Score diverge. Most are returned as the exact literal 1.0 where the recording has distinct values just below 1.0, one identical literal recurs for several unrelated tokens, and the two tokens the recording reports in the 0.95 range come back visibly higher - so the least-certain tokens of the document are no longer identifiable. The token texts, offsets and Tag values of this step match.
  Why: a client that ranks tokens by tagging confidence to find the ones to review gets a uniform 1.0 and an empty result, and any consumer treating 1.0 as a sentinel for 'not model-reported' misreads the entire token stream.
  Fix: the DetectSyntax handler's part-of-speech scorer - emit the tagger's own per-token confidence, strictly below 1.0 and differing between tokens, rather than clamping or defaulting PartOfSpeechTag.Score.
  Traces: comprehend-detect-suite-single-document#task#6.

Cause 8 of 8: DetectToxicContent returns label scores and the overall Toxicity one to two orders of magnitude below the recorded analysis, so a document's toxicity profile is flattened to near-zero. Fixture comprehend-detect-suite-single-document, step task#8.
  AWS: Smithy: DetectToxicContent(TextSegments required, LanguageCode required) -> ResultList: ListOfToxicLabels; errors InvalidRequestException / TextSizeLimitExceededException / UnsupportedLanguageException (400), InternalServerException (500). ToxicLabels = {Labels: ListOfToxicContent, Toxicity 'Overall toxicity score for the string. Value range is zero to one, where one is the highest confidence'}; ToxicContent = {Name: ToxicContentType, Score 'Model confidence in the detected content type'}. Each label carries its own model confidence for that segment and the overall Toxicity summarises them.
  Emulator: all seven $.ResultList[0].Labels[*].Score plus $.ResultList[0].Toxicity diverge. Every label score is returned one to two orders of magnitude smaller than recorded (the recording's ~1e-2 band comes back in the 1e-4..1e-5 band) and the overall Toxicity likewise, and the returned values no longer preserve which label the recording ranks highest. The label Names and the ResultList shape match.
  Why: toxicity gating is purely threshold-based ('block above 0.05, review above 0.01'). Returning scores two orders of magnitude low makes every segment pass every threshold on the emulator, so content moderation built against the emulator silently never fires, and the per-label ranking used to pick the reason for a block is lost.
  Fix: the DetectToxicContent handler's toxicity scorer - per-label model confidence computed from the segment and an overall Toxicity derived from those labels, instead of magnitudes drawn from a constant pool.
  Traces: comprehend-detect-suite-single-document#task#8.

In all eight causes the recorded numbers quoted under Evidence are THIS recording's values for ITS OWN input texts and are not themselves the requirement. The requirement is the convention: one confidence per detection, computed from that detection in the document being reported on, identical between the batch fan-out and the single-document path for the same text; a normalised SentimentScore concentrated on the reported Sentiment with distinct non-zero residuals; a per-token part-of-speech confidence strictly below 1.0; toxicity label scores and overall Toxicity on the scale of the analysed segment; and never a literal that recurs across unrelated detections, documents or operations. HTTP status 200, the absence of any error code or error message, and the response shape are already correct and must stay correct.

## Evidence
All eight steps: expected HTTP 200, got HTTP 200; replay verdict 'mismatch'; no error code and no error message involved; stub_path empty and owned_by EMPTY for each. Divergence confined to confidence-valued members.

Cause 1 - comprehend-batch-detect-suite#task#2, BatchDetectEntities:
  $.ResultList[2].Entities[0].Score: expected 0.9917884469032288, got 0.9942507743835449
  $.ResultList[2].Entities[1].Score: expected 0.9983819723129272, got 0.9964632391929626
  Recorded ordering [0] < [1]; returned ordering [0] > [1]; returned values within 0.0023 of each other.

Cause 2 - comprehend-detect-entities-bytes-without-endpoint#task#1 (cluster also covers task#3), DetectEntities:
  $.Entities[0].Score: expected 0.999344766139984, got 0.9956933259963989
  $.Entities[1].Score: expected 0.998554527759552, got 0.9965165257453918
  $.Entities[2].Score: expected 0.9968968629837036, got 0.715781033039093  <-- near-certain in AWS, middling in the emulator

Cause 3 - comprehend-detect-suite-single-document#task#1, DetectDominantLanguage:
  $.Languages[0].Score: expected 0.9877879619598388, got 0.994535505771637 (LanguageCode matches)

Cause 4 - comprehend-detect-suite-single-document#task#2, DetectEntities (all six diverge, both directions):
  [0] expected 0.9613922834396362, got 0.9965139031410217; [1] expected 1.0, got 0.9978833794593811;
  [2] expected 0.998832941055298, got 0.8286880850791931; [3] expected 0.990321397781372, got 0.8113778233528137;
  [4] expected 0.9989029169082642, got 0.9967604875564575; [5] expected 0.992952287197113, got 0.9987515807151794

Cause 5 - comprehend-detect-suite-single-document#task#4, DetectPiiEntities:
  [0] expected 0.9992809891700744, got 0.9941666722297668; [1] expected 0.9519889950752258, got 0.9924736618995667 (AWS ~0.95 returned near-certain); [2] expected 0.9999270439147948, got 0.9978617429733276

Cause 6 - comprehend-detect-suite-single-document#task#5, DetectSentiment (all four members):
  Neutral expected 0.9914856553077698, got 0.9335358142852783 (dominant member diluted)
  Positive expected 0.008444002829492092, got 0.06640077382326126 (~8x the recorded mass)
  Negative expected 6.294498598435894e-05, got 6.342651613522321e-05
  Mixed expected 7.401431048492668e-06, got exactly 0.0 (hard zero)

Cause 7 - comprehend-detect-suite-single-document#task#6, DetectSyntax (19 tokens; Tags/offsets all match):
  SyntaxTokens[0] expected 0.9999994039535522, got 1.0; [1] expected 0.9999939203262328, got 1.0; [4] expected 0.9999998807907104, got 1.0; [5] expected 0.9999991655349731, got 1.0; [10],[12],[15],[22],[24],[27],[28],[29],[30],[33],[34] likewise returned as the literal 1.0 where the recording is strictly below it; [2] and [8] returned as the SAME shared literal 0.9999899864196777; [6] expected 0.9503836631774902, got 0.9852216839790344; [11] expected 0.9517213702201844, got 0.9638554453849792

Cause 8 - comprehend-detect-suite-single-document#task#8, DetectToxicContent (7 labels + overall):
  Labels[0] expected 0.018200000748038292, got 0.0005714285653084517; Labels[1] expected 0.023900000378489494, got 0.00019417474686633795; Labels[2] expected 0.024800000712275505, got 0.00013986013073008507; Labels[3] expected 0.01860000006854534, got 4.889975389232859e-05; Labels[4] expected 0.06069999933242798, got 5.037783193984069e-05; Labels[5] expected 0.0198999997228384, got 0.00022988505952525884; Labels[6] expected 0.01080000028014183, got 3.696857675095089e-05; Toxicity expected 0.02260000072419643, got 0.001270890235900879

Cross-cause signature of ONE shared pool: the exact literal 1.0 and the repeated 0.9999899864196777 appear for part-of-speech scores in both the single-document and the batch syntax steps; an exact 0.0 for SentimentScore.Mixed appears in both DetectSentiment and BatchDetectSentiment; and the same near-1.0 band is returned for entity, PII and key-phrase detections of unrelated types - i.e. the batch and single-document handlers fill these members from the same table instead of from a detector.

## Steps to Reproduce
1. Clone the repo, boot the emulator from the checkout and replay the wire corpus (replay_wire_corpus). Fixtures comprehend-batch-detect-suite, comprehend-detect-entities-bytes-without-endpoint and comprehend-detect-suite-single-document replay with no blocked or errored step; replay reports stub_path empty and owned_by EMPTY for every step named below.
2. Cause 1: comprehend-batch-detect-suite step task#2 - BatchDetectEntities over the fixture's three-document TextList. Read $.ResultList[2].Entities[*].Score: both diverge and their relative order flips while Text/Type/offsets match.
3. Cause 2: comprehend-detect-entities-bytes-without-endpoint step task#1 (and task#3) - DetectEntities on plain text with no EndpointArn. Read $.Entities[*].Score: all three diverge and the third, near-certain in the recording, comes back around 0.72.
4. Cause 3: comprehend-detect-suite-single-document step task#1 - DetectDominantLanguage. $.Languages[0].Score diverges while LanguageCode matches.
5. Cause 4: same fixture step task#2 - DetectEntities. All six $.Entities[*].Score diverge; two near-certain entities come back in the low 0.8s and the entity recorded at exactly 1.0 comes back below it.
6. Cause 5: same fixture step task#4 - DetectPiiEntities. All three $.Entities[*].Score diverge; the detection recorded at ~0.952 comes back near 0.992, collapsing the spread.
7. Cause 6: same fixture step task#5 - DetectSentiment. All four SentimentScore members diverge; Mixed is exactly 0.0 and the dominant Neutral member is diluted with mass in Positive.
8. Cause 7: same fixture step task#6 - DetectSyntax. Read $.SyntaxTokens[*].PartOfSpeech.Score: 19 tokens diverge, most returned as the literal 1.0, two sharing one literal; confirm Tag/offsets still match so only the scorer is at fault.
9. Cause 8: same fixture step task#8 - DetectToxicContent. Read $.ResultList[0].Labels[*].Score and $.ResultList[0].Toxicity: all eight values are returned one to two orders of magnitude below the recording.
10. Re-replay ALL THREE fixtures after the fix: every step listed above (comprehend-batch-detect-suite#task#2, comprehend-detect-entities-bytes-without-endpoint#task#1 and #task#3, and comprehend-detect-suite-single-document#task#1, #task#2, #task#4, #task#5, #task#6, #task#8) must match, not only the representative task#2.
