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
Issue-Commit: e49aac77b0b4535f54865f884a177c4a6632a72b

# Comprehend single-document and batch inference confidence scores are synthesized per shape instead of computed from the submitted detection (8 causes)

> _Note: this issue was identified against the code base at commit `e49aac77b0b4535f54865f884a177c4a6632a72b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchDetectEntities

## Description
EIGHT net-new root causes (eight distinct divergence clusters) in the comprehend crate's synchronous in-process inference engine, specifically in the CONFIDENCE SCORER shared by the BatchDetect* fan-out and the single-document Detect* handlers. A fixer must close all EIGHT causes before submitting.

In every one of the eight steps the emulator answers HTTP 200 exactly as recorded, with NO error code and NO error message, and the response envelope and the non-confidence annotation content are CORRECT: ResultList/ErrorList are present, per-document Index values are right, and entity Text/Type, PII Type, SyntaxToken Text/TokenId/Tag, toxic-label Name, the DominantLanguage LanguageCode and the DetectSentiment Sentiment enum all match. The divergence is confined to the modelled confidence members (Entity.Score, PiiEntity.Score, DominantLanguage.Score, SentimentScore.{Positive,Negative,Neutral,Mixed}, PartOfSpeechTag.Score, ToxicContent.Score and ToxicLabels.Toxicity). Those members are filled from a per-shape/per-type constant or ratio table in the response builder instead of being the detector's own confidence for the detection being reported, which is why the values land inside narrow bands, re-use literals across unrelated detections, and invert the ordering AWS reports between siblings and between documents of the same batch.

PRIOR ART (named, NOT covering): 20261201T185428Z-comprehend-batch-and-targeted-inference-responses-are-synthesized.md is OPEN and describes the same component family, but its Issue-Trace/Issue-Step binds only comprehend-batch-detect-suite#task#1 and its Issue-Trace-Ids carry BARE fixture ids with no '#step' half, so none of the eight clusters below is bound to its replay key; replay reports owned_by EMPTY and stub_path EMPTY for all eight. 20261204T143807Z-comprehend-batchdetecttargetedsentiment-fan-out-returns-a-different-entity-set.md and 20261205T061246Z-comprehend-detectkeyphrases-segments-a-single-document-into-a.md are OPEN and own comprehend-batch-detect-suite#task#6 and comprehend-detect-suite-single-document#task#3 respectively; those two steps are deliberately NOT part of this bundle.

Cause 1 of 8: BatchDetectEntities returns entity confidences that are not the extractor's, inverting the within-document ranking of a document's entities. Fixture comprehend-batch-detect-suite, step task#2.
  AWS: Smithy: BatchDetectEntities(TextList required, CustomerInputStringList @length min 1, sensitive; LanguageCode required) -> ResultList: ListOfDetectEntitiesResult (required) + ErrorList: BatchItemErrorList (required); errors BatchSizeLimitExceededException / InvalidRequestException / TextSizeLimitExceededException / UnsupportedLanguageException (400), InternalServerException (500). Entity.Score is documented 'The level of confidence that Amazon Comprehend has in the accuracy of the detection.' The batch form is a fan-out: document i's Entities[j].Score must be the value single-document DetectEntities would return for that text, so two entities of one document that carry different amounts of evidence come back at visibly different confidences and in a stable relative order.
  Emulator: the two entity scores of the batch's third document diverge while every entity Text, Type and offset of the step matches, and the ORDER of the pair flips: the entity the recording reports as the less confident of the two is returned as the more confident one. Documents 0 and 1 of the same batch match, so the scorer is not uniformly offset - it is sourced from a table keyed on the shape, not on the detection.
  Why: entity consumers threshold Score to drop noise ('index only above 0.99') and rank by Score to pick the entities to act on. A table-sourced confidence changes which entities a document contributes and reverses which of two entities is trusted, silently - every value is a legal Float and nothing in the response signals the substitution.
  Fix: the BatchDetectEntities handler's entity scorer in the comprehend crate - derive each Entity.Score from that entity's own evidence in that document through the same path the single-document handler uses, instead of filling the member from a per-shape constant in the response builder.
  Traces: comprehend-batch-detect-suite#task#2.

Cause 2 of 8: DetectEntities on the Bytes/semi-structured path collapses a near-certain entity to roughly three quarters confidence. Fixture comprehend-detect-entities-bytes-without-endpoint, steps task#1 and task#3.
  AWS: Smithy: DetectEntities(Text: CustomerInputString @length min 1 sensitive, LanguageCode, EndpointArn @length 0..256 pattern '^arn:aws(-[^:]+)?:comprehend:[a-zA-Z0-9-]*:[0-9]{12}:entity-recognizer-endpoint/[a-zA-Z0-9](-*[a-zA-Z0-9])*$', Bytes: SemiStructuredDocumentBlob @length min 1, DocumentReaderConfig) -> Entities: ListOfEntities, DocumentMetadata, DocumentType, Blocks, Errors; errors InvalidRequestException / TextSizeLimitExceededException / UnsupportedLanguageException (400), ResourceUnavailableException (404), InternalServerException (500). Entity.Score is the detection confidence as above; it does not change character because the document arrived as Bytes rather than Text.
  Emulator: all three entity scores diverge while Text, Type, offsets, DocumentMetadata and DocumentType match. Two diverge in the fourth decimal, but the third entity - which the recording reports as near-certain, in line with its siblings - is returned at roughly 0.72, about 0.28 below the recorded value, so the document acquires a 'weak' entity that AWS does not report and the three entities' ranking changes.
  Why: a client that filters at any plausible confidence threshold drops that entity on the emulator and keeps it on AWS, so the entity set a document yields differs between the two for the same bytes.
  Fix: the DetectEntities handler's entity scorer on the Bytes/DocumentReaderConfig path - emit the detector's own per-entity confidence rather than a per-type default.
  Traces: comprehend-detect-entities-bytes-without-endpoint#task#1 (cluster also covers comprehend-detect-entities-bytes-without-endpoint#task#3).

Cause 3 of 8: DetectDominantLanguage returns a language confidence that is not derived from the document. Fixture comprehend-detect-suite-single-document, step task#1.
  AWS: Smithy: DetectDominantLanguage(Text required, CustomerInputString @length min 1, sensitive) -> Languages: ListOfDominantLanguages; errors InvalidRequestException / TextSizeLimitExceededException (400), InternalServerException (500). DominantLanguage = {LanguageCode (RFC 5646), Score 'The level of confidence that Amazon Comprehend has in the accuracy of the detection'}.
  Emulator: $.Languages[0].Score diverges while LanguageCode matches - the emulator reports a HIGHER confidence than the recording for the same text, so the amount of evidence the document actually gives for its language is not reflected.
  Why: language-routing clients gate on Languages[0].Score ('auto-translate above the threshold, otherwise queue for human review'). A confidence that does not come from the text routes documents to the wrong branch, and overstating it is the unsafe direction: documents AWS would hold for review are auto-processed.
  Fix: the DetectDominantLanguage handler's language scorer - compute the confidence from the submitted text instead of returning a constant for the detected language.
  Traces: comprehend-detect-suite-single-document#task#1.

Cause 4 of 8: single-document DetectEntities flattens or collapses every entity confidence, including one the recording reports as exactly fully certain. Fixture comprehend-detect-suite-single-document, step task#2.
  AWS: Smithy: DetectEntities as in cause 2; Entity.Score as documented there. A value of exactly 1.0 is a legal and meaningful report ('fully certain'), and a document's entities carry mutually distinct confidences.
  Emulator: all six entity scores of the document diverge while every Text, Type and offset matches. The entity the recording reports at exactly 1.0 is returned just below it; two entities the recording reports as near-certain are returned around 0.81 and 0.83, i.e. ~0.18 low, which makes them the two weakest entities of the document when the recording ranks them above siblings; and the remaining three move in the third or fourth decimal. The returned set therefore has a different ordering and a different spread from the recorded set.
  Why: as in cause 2 - thresholding and ranking by Score decide which entities are indexed, displayed or escalated, and an 0.18 collapse crosses every realistic threshold.
  Fix: the shared entity scorer behind DetectEntities/BatchDetectEntities - one confidence per entity computed from that entity's evidence in the submitted text, with exact 1.0 preserved when the detector is certain.
  Traces: comprehend-detect-suite-single-document#task#2.

Cause 5 of 8: DetectPiiEntities scores PII detections from the pool, inverting which PII entity is the least trustworthy. Fixture comprehend-detect-suite-single-document, step task#4.
  AWS: Smithy: DetectPiiEntities(Text required @length min 1, LanguageCode required) -> Entities: ListOfPiiEntities; errors InvalidRequestException / TextSizeLimitExceededException / UnsupportedLanguageException (400), InternalServerException (500). PiiEntity = {Score 'The level of confidence that Amazon Comprehend has in the accuracy of the detection', Type: PiiEntityType, BeginOffset, EndOffset}.
  Emulator: all three PII entity scores diverge while every Type and offset matches. The entity the recording reports clearly below its siblings (around 0.95, against two siblings at 0.999+) is returned at 0.992 - inside the same near-certain band as the others - so the document no longer has a least-confident PII detection, and the other two are returned below their recorded values. Every returned value sits in a band ~0.004 wide where the recording spreads them over ~0.048.
  Why: PII redaction pipelines threshold Score to decide what to mask and what to send for review; a detection AWS flags as uncertain is the one a reviewer must see. Flattening it into the near-certain band makes the review queue empty on the emulator while the same call on AWS populates it, so redaction behaviour validated against the emulator does not transfer.
  Fix: the DetectPiiEntities handler's PII scorer - emit the PII detector's own per-entity confidence instead of a per-PiiEntityType constant.
  Traces: comprehend-detect-suite-single-document#task#4.

Cause 6 of 8: DetectSentiment returns a SentimentScore distribution that is not the document's - the dominant member is diluted and mass is moved into members the recording reports as negligible. Fixture comprehend-detect-suite-single-document, step task#5.
  AWS: Smithy: DetectSentiment(Text required, CustomerInputString @length min 1, sensitive; LanguageCode required) -> Sentiment: SentimentType, SentimentScore; errors as in cause 5. SentimentScore = {Positive, Negative, Neutral, Mixed}, each documented 'The level of confidence that Amazon Comprehend has in the accuracy of its detection of the <SENTIMENT> sentiment'. The four members form ONE distribution for the document, concentrated on the reported Sentiment, with residual members at mutually distinct magnitudes that can span several orders.
  Emulator: all FOUR members diverge while the Sentiment enum matches. The dominant member is diluted by ~0.058, and that mass reappears in another member at roughly eight times its recorded value; the smallest residual is returned at about six to seven times its recorded magnitude, so the distribution's shape - not just its precision - is wrong, while the one member that happens to agree does so only in the fifth decimal.
  Why: clients branch on the whole distribution, not only on Sentiment ('confident only above 0.99', 'ambiguous if a second sentiment exceeds 0.05', log-scale comparison of residuals). Diluting the dominant member below a 0.99 gate flips a decisive verdict to ambiguous, and inflating a residual past 0.05 raises an ambiguity flag AWS would not raise.
  Fix: the DetectSentiment handler's sentiment scorer - one normalised distribution computed from the submitted text and concentrated on the reported Sentiment, with residual members derived from that text rather than from floor/epsilon constants.
  Traces: comprehend-detect-suite-single-document#task#5.

Cause 7 of 8: DetectSyntax returns part-of-speech confidences from a small set of near-1.0 literals, so the tagger's per-token certainty - including the tokens AWS reports as fully certain - is not reproduced. Fixture comprehend-detect-suite-single-document, step task#6.
  AWS: Smithy: DetectSyntax(Text required, CustomerInputString @length min 1, sensitive; LanguageCode: SyntaxLanguageCode required) -> SyntaxTokens: ListOfSyntaxTokens; errors as in cause 5. SyntaxToken = {TokenId, Text @length min 1, BeginOffset, EndOffset, PartOfSpeech: PartOfSpeechTag}; PartOfSpeechTag = {Tag: PartOfSpeechTagType, Score 'The confidence that Amazon Comprehend has that the part of speech was correctly identified'}. The score is the tagger's own per-token confidence: unambiguous tokens come back at exactly full certainty and ambiguous ones measurably lower, so the member distinguishes tokens within one document.
  Emulator: thirty-five tokens diverge in $.SyntaxTokens[*].PartOfSpeech.Score while every token's Text, TokenId, BeginOffset, EndOffset and Tag match - so only the scorer is at fault. Tokens the recording reports at exactly 1.0 are returned as near-1.0 literals just below it; conversely the two tokens the recording singles out as uncertain (around 0.950 and 0.952) are returned HIGHER, at about 0.985 and 0.964, and another token recorded at 0.991 is returned at 0.99997. The emulator therefore reports more certainty precisely where AWS reports less, and the within-document ordering of 'which tokens need review' is destroyed.
  Why: a client that ranks tokens by tagging confidence to build a review queue, or treats exact 1.0 as 'no need to check', gets a queue derived from the emulator's literal table rather than from the text - and the tokens AWS would flag are exactly the ones the emulator reports as most certain.
  Fix: the shared part-of-speech scorer behind DetectSyntax/BatchDetectSyntax - emit the tagger's own confidence per token, preserving exact full certainty, and remove the near-1.0 literal fallback in the response builder.
  Traces: comprehend-detect-suite-single-document#task#6.

Cause 8 of 8: DetectToxicContent returns label scores and the overall Toxicity one to three orders of magnitude below the recording, as unrounded reciprocal-looking ratios rather than model confidences. Fixture comprehend-detect-suite-single-document, step task#8.
  AWS: Smithy: DetectToxicContent(TextSegments required, ListOfTextSegments @length min 1, sensitive; LanguageCode required) -> ResultList: ListOfToxicLabels; errors InvalidRequestException / TextSizeLimitExceededException / UnsupportedLanguageException (400), InternalServerException (500). ToxicLabels = {Labels: ListOfToxicContent, Toxicity 'Overall toxicity score for the string. Value range is zero to one, where one is the highest confidence.'}; ToxicContent = {Name: ToxicContentType, Score 'Model confidence in the detected content type. Value range is zero to one, where one is highest confidence.'} So each Labels[i].Score is the model's confidence for that content type on that segment, and Toxicity is the segment's overall score - both properties of the segment's text.
  Emulator: all seven Labels[*].Score values and the segment's Toxicity diverge while every Labels[*].Name and the label ordering match. Every returned value is far BELOW the recorded one - the smallest by roughly a factor of 30, the largest gap by roughly three orders of magnitude - and the overall Toxicity is returned about eighteen times lower than recorded. The recorded values are quantised to four decimal places; the returned ones are full-precision ratios of the form 1/N (e.g. exactly 1/1750 for one label). Hypothesis: the scorer is computing a term-count-over-length ratio in the response builder rather than invoking a toxicity model, which would explain both the uniform underestimation and the reciprocal form; neither the Smithy model nor the recording states the mechanism.
  Why: moderation clients compare Toxicity and each Labels[].Score against a configured threshold to block, hold or pass content. Scores that are uniformly orders of magnitude too low mean nothing ever crosses the threshold on the emulator, so a moderation policy tested against it passes content AWS would block - and because the labels and the envelope are correct, the response looks healthy.
  Fix: the DetectToxicContent handler's toxicity scorer - produce one confidence per ToxicContentType and one overall Toxicity from the submitted segment, on the documented zero-to-one scale and at the precision AWS reports, instead of deriving them from a count/length ratio.
  Traces: comprehend-detect-suite-single-document#task#8.

In all eight causes the recorded float literals quoted under Evidence are THIS recording's values for ITS OWN input texts and are NOT themselves the requirement. The requirement is the convention: exactly one confidence per detection, computed from that detection in the document being reported on; identical between the batch fan-out and the single-document path for the same text; a normalised SentimentScore concentrated on the reported Sentiment with per-document residuals and no literal shared between members; exact full certainty preserved where the detector is certain; toxicity scores on the documented zero-to-one scale; and never a float literal or ratio that recurs across unrelated detections, documents, members or operations, nor a value that inverts the ordering AWS reports between siblings. HTTP status 200, the absence of any error code or error message, the ResultList/ErrorList/Index envelope and all non-confidence annotation content are already correct and must stay correct.

## Evidence
All eight clusters: expected HTTP 200, got HTTP 200; replay verdict 'mismatch'; NO error code and NO error message involved; stub_path EMPTY and owned_by EMPTY for every cluster. Cluster keys are service=comprehend|<operation>|status=200->200|keys=<the confidence members listed below>.

Cause 1 - comprehend-batch-detect-suite#task#2, BatchDetectEntities (affected_count 1; all Text/Type/offsets match, documents 0 and 1 match entirely):
  $.ResultList[2].Entities[0].Score: expected 0.9917884469032288, got 0.9942507743835449
  $.ResultList[2].Entities[1].Score: expected 0.9983819723129272, got 0.9964632391929626
  -> recorded order Entities[1] > Entities[0]; returned order Entities[0] > Entities[1] (pair inverted).

Cause 2 - comprehend-detect-entities-bytes-without-endpoint#task#1, DetectEntities (affected_count 2; cluster also covers #task#3):
  $.Entities[0].Score: expected 0.999344766139984, got 0.9956933259963989
  $.Entities[1].Score: expected 0.998554527759552, got 0.9965165257453918
  $.Entities[2].Score: expected 0.9968968629837036, got 0.715781033039093   <-- near-certain entity returned at ~0.72

Cause 3 - comprehend-detect-suite-single-document#task#1, DetectDominantLanguage (LanguageCode matches):
  $.Languages[0].Score: expected 0.9877879619598388, got 0.994535505771637 (confidence OVERSTATED)

Cause 4 - comprehend-detect-suite-single-document#task#2, DetectEntities (all Text/Type/offsets match):
  $.Entities[0].Score: expected 0.9613922834396362, got 0.9965139031410217
  $.Entities[1].Score: expected 1.0, got 0.9978833794593811                 <-- exact full certainty lost
  $.Entities[2].Score: expected 0.998832941055298, got 0.8286880850791931    <-- ~0.17 collapse
  $.Entities[3].Score: expected 0.990321397781372, got 0.8113778233528137    <-- ~0.18 collapse
  $.Entities[4].Score: expected 0.9989029169082642, got 0.9967604875564575
  $.Entities[5].Score: expected 0.992952287197113, got 0.9987515807151794

Cause 5 - comprehend-detect-suite-single-document#task#4, DetectPiiEntities (all Type/offsets match):
  $.Entities[0].Score: expected 0.9992809891700744, got 0.9941666722297668
  $.Entities[1].Score: expected 0.9519889950752258, got 0.9924736618995667   <-- the recorded WEAK detection returned near-certain
  $.Entities[2].Score: expected 0.9999270439147948, got 0.9978617429733276
  -> recorded spread ~0.048 across the three; returned spread ~0.004.

Cause 6 - comprehend-detect-suite-single-document#task#5, DetectSentiment (Sentiment enum matches; all four members diverge):
  $.SentimentScore.Neutral:  expected 0.9914856553077698,    got 0.9334864020347595   (dominant member diluted ~0.058)
  $.SentimentScore.Positive: expected 0.008444002829492092,  got 0.06640077382326126  (~7.9x the recorded mass)
  $.SentimentScore.Mixed:    expected 7.401431048492668e-06, got 4.938929123454727e-05 (~6.7x)
  $.SentimentScore.Negative: expected 6.294498598435894e-05, got 6.342651613522321e-05

Cause 7 - comprehend-detect-suite-single-document#task#6, DetectSyntax (35 tokens; every Text/TokenId/BeginOffset/EndOffset/Tag matches):
  $.SyntaxTokens[3].PartOfSpeech.Score:  expected 1.0, got 0.9998780488967896
  $.SyntaxTokens[7].PartOfSpeech.Score:  expected 1.0, got 0.9999868869781494
  $.SyntaxTokens[8].PartOfSpeech.Score:  expected 1.0, got 0.9999629855155945
  $.SyntaxTokens[9].PartOfSpeech.Score:  expected 1.0, got 0.9999762177467346
  $.SyntaxTokens[6].PartOfSpeech.Score:  expected 0.9503836631774902, got 0.9852121472358704  <-- uncertain token returned MORE certain
  $.SyntaxTokens[11].PartOfSpeech.Score: expected 0.9517213702201844, got 0.9638429284095764  <-- same direction
  $.SyntaxTokens[15].PartOfSpeech.Score: expected 0.9910897016525269, got 0.9999657869338989  <-- pushed into the near-1.0 band
  $.SyntaxTokens[0..34].PartOfSpeech.Score: 35 tokens diverge in total, the returned values clustered in a narrow near-1.0 band.

Cause 8 - comprehend-detect-suite-single-document#task#8, DetectToxicContent (all Labels[*].Name and ordering match):
  $.ResultList[0].Labels[0].Score: expected 0.018200000748038292, got 0.0005714285653084517  (~32x low; equals 1/1750 exactly)
  $.ResultList[0].Labels[1].Score: expected 0.023900000378489494, got 0.00019417474686633795 (~123x low)
  $.ResultList[0].Labels[2].Score: expected 0.024800000712275505, got 0.00013986013073008507 (~177x low)
  $.ResultList[0].Labels[3].Score: expected 0.01860000006854534,  got 4.889975389232859e-05   (~380x low)
  $.ResultList[0].Labels[4].Score: expected 0.06069999933242798,  got 5.037783193984069e-05   (~1200x low)
  $.ResultList[0].Labels[5].Score: expected 0.0198999997228384,   got 0.00022988505952525884  (~87x low)
  $.ResultList[0].Labels[6].Score: expected 0.01080000028014183,  got 3.696857675095089e-05   (~292x low)
  $.ResultList[0].Toxicity:        expected 0.02260000072419643,  got 0.001270890235900879    (~18x low)
  -> recorded values are quantised to 4 decimals; returned values are full-precision 1/N-shaped ratios.

Pooling signature across the bundle: the diverging members are confined to Score/SentimentScore/Toxicity while every sibling member that identifies WHAT was detected (Text, Type, Tag, Name, LanguageCode, offsets, TokenId) matches, and the returned confidences bunch into narrow bands that invert the recorded ordering in causes 1, 4, 5 and 7. These are properties of the emulator's table, not of any submitted text.

## Steps to Reproduce
1. Clone the repo, boot the emulator from the checkout and replay the wire corpus (replay_wire_corpus). Fixtures comprehend-batch-detect-suite, comprehend-detect-entities-bytes-without-endpoint and comprehend-detect-suite-single-document all replay with no blocked and no errored step; replay reports stub_path EMPTY and owned_by EMPTY for all eight steps below.
2. Cause 1: comprehend-batch-detect-suite step task#2 - BatchDetectEntities over the fixture's three-document TextList. Confirm HTTP 200, three ResultList entries with correct Index and an empty ErrorList, and every entity Text/Type/offset matching. Then read $.ResultList[2].Entities[0].Score and [1].Score: both diverge and the pair's order is inverted relative to the recording, while documents 0 and 1 match entirely.
3. Cause 2: comprehend-detect-entities-bytes-without-endpoint step task#1 - DetectEntities with Bytes and no EndpointArn. Read $.Entities[*].Score: all three diverge and $.Entities[2].Score comes back around 0.72 against a recorded ~0.997. Confirm Text/Type/offsets/DocumentMetadata/DocumentType match. Step task#3 of the same fixture diverges identically (same cluster).
4. Cause 3: comprehend-detect-suite-single-document step task#1 - DetectDominantLanguage. Read $.Languages[0].Score: returned higher than recorded while LanguageCode matches.
5. Cause 4: same fixture step task#2 - DetectEntities. Read all six $.Entities[*].Score: the entity recorded at exactly 1.0 is returned below it, and $.Entities[2]/[3] come back around 0.83/0.81 against recorded ~0.999/~0.990, changing which entities are the document's weakest.
6. Cause 5: same fixture step task#4 - DetectPiiEntities. Read $.Entities[*].Score: the detection recorded at ~0.952 is returned at ~0.992, inside the same band as its two near-certain siblings, so the document has no least-confident PII detection; Types and offsets match.
7. Cause 6: same fixture step task#5 - DetectSentiment. Read all four $.SentimentScore members: the dominant member is diluted ~0.058 and that mass reappears in another member at ~8x its recorded value, with the smallest residual ~6-7x too large; the Sentiment enum matches.
8. Cause 7: same fixture step task#6 - DetectSyntax. Read $.SyntaxTokens[*].PartOfSpeech.Score for all 35 diverging tokens: tokens recorded at exactly 1.0 come back just below it, and the tokens recorded as uncertain (~0.950, ~0.952, ~0.991) come back HIGHER. Confirm every Text/TokenId/BeginOffset/EndOffset/Tag matches, so only the scorer is at fault.
9. Cause 8: same fixture step task#8 - DetectToxicContent. Read $.ResultList[0].Labels[*].Score and $.ResultList[0].Toxicity: every value is 1-3 orders of magnitude below the recording and is a full-precision 1/N-shaped ratio (e.g. 0.0005714285653084517 = 1/1750) against recorded 4-decimal values; Labels[*].Name and ordering match. Apply any plausible moderation threshold and confirm nothing crosses it on the emulator while the recorded values do.
10. After the fix, re-replay ALL EIGHT steps - comprehend-batch-detect-suite#task#2, comprehend-detect-entities-bytes-without-endpoint#task#1 and #task#3, and comprehend-detect-suite-single-document#task#1, #task#2, #task#4, #task#5, #task#6 and #task#8 - not only the representative task#2. Every Score / SentimentScore member / PartOfSpeech.Score / ToxicContent.Score / Toxicity must match, with HTTP 200, no error, and the envelope and all non-confidence annotation content unchanged.
