Issue-Source: trace-sweep-divergence
Issue-Trace: comprehend-batch-detect-suite
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: comprehend-batch-detect-suite
Issue-Shape-Id: com.amazonaws.comprehend#Comprehend_20171127
Issue-Key: comprehend|BatchDetectDominantLanguage|2xx->2xx|$.ResultList[*].Languages[*].Score
Issue-Key: comprehend|BatchDetectKeyPhrases|2xx->2xx|$.ResultList[*].KeyPhrases[*].Score
Issue-Key: comprehend|BatchDetectSentiment|2xx->2xx|$.ResultList[*].SentimentScore.Mixed
Issue-Key: comprehend|BatchDetectSentiment|2xx->2xx|$.ResultList[*].SentimentScore.Negative
Issue-Key: comprehend|BatchDetectSentiment|2xx->2xx|$.ResultList[*].SentimentScore.Neutral
Issue-Key: comprehend|BatchDetectSentiment|2xx->2xx|$.ResultList[*].SentimentScore.Positive
Issue-Key: comprehend|BatchDetectSyntax|2xx->2xx|$.ResultList[*].SyntaxTokens[*].PartOfSpeech.Score
Issue-Commit: 48c859752ffcc059bfe2ea8e0d5ab73c12c488ba

# Comprehend BatchDetect fan-out confidence members are filled from a per-shape table instead of the document being scored (4 causes)

> _Note: this issue was identified against the code base at commit `48c859752ffcc059bfe2ea8e0d5ab73c12c488ba`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchDetectDominantLanguage

## Description
FOUR net-new root causes (four distinct divergence clusters, one per operation) in the comprehend crate's in-process inference engine, specifically in the CONFIDENCE SCORER used by the BatchDetect* fan-out for DominantLanguage, KeyPhrases, Sentiment and Syntax. A fixer must close all FOUR causes before submitting.

In all four steps the emulator answers HTTP 200 exactly as recorded, with NO error code and NO error message, and the envelope and the non-confidence annotation content are CORRECT: ResultList/ErrorList are present, per-document Index values are right, the recorded number of documents comes back, and every KeyPhrase Text/BeginOffset/EndOffset, SyntaxToken Text/TokenId/offsets/PartOfSpeech.Tag, the DominantLanguage LanguageCode and the per-document Sentiment enum all match. The divergence is confined to the modelled confidence members (DominantLanguage.Score, KeyPhrase.Score, SentimentScore.{Positive,Negative,Neutral,Mixed}, PartOfSpeechTag.Score). Those members are filled from a per-shape/per-type constant or ratio table in the response builder rather than being the detector's own confidence for the detection being reported, which is why the returned values bunch into narrow bands, recur as literals across unrelated detections and documents, lose exact full certainty, and invert the ordering AWS reports between siblings and between documents of the SAME batch.

PRIOR ART (named, NOT covering): 20261205T230044Z-comprehend-single-document-and-batch-inference-confidence-scores.md is OPEN and describes the same scorer component, but its Issue-Key/Issue-Trace-Ids cover BatchDetectEntities and the single-document Detect* paths only; replay reports owned_by EMPTY and stub_path EMPTY for all four clusters below, so a fixer closing that issue never re-replays these four steps. 20261201T185428Z-comprehend-batch-and-targeted-inference-responses-are-synthesized.md is OPEN and discusses this fixture, but its replay pointer carries bare fixture ids with no '#step' half, so it binds none of these clusters. 20261204T143807Z-comprehend-batchdetecttargetedsentiment-fan-out-returns-a-different-entity-set.md and 20261206T002929Z-comprehend-batch-targeted-sentiment-co-reference-groups-mention.md own comprehend-batch-detect-suite#task#6, and the confidence-scores issue above owns #task#2; those two steps are deliberately NOT part of this bundle.

Cause 1 of 4: BatchDetectDominantLanguage returns language confidences that are not derived from the documents, flattening them into one narrow band and reordering which document's language detection is the most confident. Fixture comprehend-batch-detect-suite, step task#1.
  AWS: Smithy: BatchDetectDominantLanguage(TextList required, CustomerInputStringList @length min 1, sensitive; NO LanguageCode input) -> ResultList: ListOfDetectDominantLanguageResult (required) + ErrorList: BatchItemErrorList (required); errors BatchSizeLimitExceededException / InvalidRequestException / TextSizeLimitExceededException (400), InternalServerException (500) - note this operation has NO UnsupportedLanguageException. DominantLanguage = {LanguageCode (RFC 5646), Score 'The level of confidence that Amazon Comprehend has in the accuracy of the detection.'}. The batch form is a fan-out: document i's Languages[0].Score must be the value single-document DetectDominantLanguage would return for that text, so documents that give different amounts of evidence for their language come back at visibly different confidences in a stable relative order.
  Emulator: all three documents' $.ResultList[i].Languages[0].Score diverge while every LanguageCode matches. The three returned values sit inside a band about 0.004 wide where the recording spreads them over about 0.026, and the ranking is destroyed: the document the recording reports as the LEAST confident of the three is returned as the MOST confident, and the one the recording reports as most confident is returned lowest. The scorer is therefore not uniformly offset - it is keyed on the shape, not on the document.
  Why: language-routing clients gate on Languages[0].Score per document ('auto-translate above the threshold, otherwise queue for human review') and compare documents of a batch against each other to pick which to re-check. A confidence that does not come from the text routes documents to the wrong branch and reverses which document is trusted, silently: every returned value is a legal Float and nothing in the response signals the substitution.
  Fix: the BatchDetectDominantLanguage handler's language scorer in the comprehend crate - derive each document's Score from that document's own evidence through the same path the single-document handler uses, instead of filling the member from a per-shape constant in the response builder.
  Traces: comprehend-batch-detect-suite#task#1.

Cause 2 of 4: BatchDetectKeyPhrases pins key-phrase confidences into a near-1.0 band, so the one phrase AWS reports as only moderately confident comes back near-certain. Fixture comprehend-batch-detect-suite, step task#3.
  AWS: Smithy: BatchDetectKeyPhrases(TextList required, CustomerInputStringList @length min 1, sensitive; LanguageCode required) -> ResultList: ListOfDetectKeyPhrasesResult (required) + ErrorList (required); errors BatchSizeLimitExceededException / InvalidRequestException / TextSizeLimitExceededException / UnsupportedLanguageException (400), InternalServerException (500). KeyPhrase = {Score 'The level of confidence that Amazon Comprehend has in the accuracy of the detection.', Text @length min 1, BeginOffset, EndOffset}. Score is the extractor's confidence for THAT phrase in THAT document, so a weakly-supported phrase comes back measurably below its siblings and a document's phrases carry mutually distinct confidences.
  Emulator: six key-phrase scores across the batch's three documents diverge while every phrase Text, BeginOffset and EndOffset matches. Most move only in the fourth or fifth decimal, but the single phrase the recording reports as moderately confident (about 0.91, clearly below its near-certain siblings) is returned at about 0.9999, i.e. roughly 0.09 too high and inside the same near-certain band as everything else. The document therefore no longer has a least-confident phrase, and several sibling pairs are returned in inverted order.
  Why: key-phrase consumers threshold Score to drop noise and rank by Score to choose the phrases to index, display or send for review. Pushing the one weak phrase into the near-certain band means the phrase AWS marks as questionable is accepted without review on the emulator, and the within-document ranking a client acts on is the emulator's table rather than the document's content.
  Fix: the BatchDetectKeyPhrases handler's phrase scorer - emit the extractor's own confidence per extracted phrase, shared with the single-document DetectKeyPhrases path, instead of a per-shape near-1.0 literal in the response builder.
  Traces: comprehend-batch-detect-suite#task#3.

Cause 3 of 4: BatchDetectSentiment returns a SentimentScore distribution whose SHAPE is wrong for every document - the dominant member is diluted and the residual members are replaced by pooled epsilon-scale literals. Fixture comprehend-batch-detect-suite, step task#4.
  AWS: Smithy: BatchDetectSentiment(TextList required, CustomerInputStringList @length min 1, sensitive; LanguageCode required) -> ResultList: ListOfDetectSentimentResult (required) + ErrorList (required); errors as in cause 2. SentimentScore = {Positive, Negative, Neutral, Mixed}, each documented 'The level of confidence that Amazon Comprehend has in the accuracy of its detection of the <SENTIMENT> sentiment'. The four members form ONE distribution per document, concentrated on that document's reported Sentiment, with residual members at mutually distinct magnitudes that can span several orders of magnitude and are properties of that document's text.
  Emulator: ALL TWELVE members across the batch's three documents diverge while every per-document Sentiment enum matches. The dominant member of each document is diluted (by about 0.16 on one document and about 0.02 on another) and that mass reappears in a member the recording reports as negligible - one residual comes back roughly thirty times its recorded value and another roughly five hundred times. In the opposite direction, residual members the recording reports as small-but-real collapse to an epsilon-scale band around 5e-05 (one about ninety times too low, another about fifty times too low), and within one document two different residual members come back at nearly the same epsilon value - a pooled literal, not a per-document computation. The distribution's shape, not merely its precision, is wrong for every document of the batch.
  Why: clients branch on the whole distribution, not only on Sentiment ('confident only above 0.99', 'ambiguous if a second sentiment exceeds 0.05', log-scale comparison of residuals). Diluting the dominant member below a confidence gate flips a decisive verdict to ambiguous, inflating a residual past an ambiguity threshold raises a flag AWS would not raise, and collapsing a real residual to epsilon hides one AWS does report - all while the Sentiment enum agrees, so the response looks healthy.
  Fix: the BatchDetectSentiment handler's sentiment scorer - one normalised distribution per document computed from that document's text and concentrated on its reported Sentiment, with residual members derived from the text rather than from floor/epsilon constants, and identical to what the single-document DetectSentiment path returns for the same text.
  Traces: comprehend-batch-detect-suite#task#4.

Cause 4 of 4: BatchDetectSyntax returns part-of-speech confidences from a narrow band of near-1.0 literals, losing the exact full certainty AWS reports and erasing the per-token 'the tagger was unsure here' signal. Fixture comprehend-batch-detect-suite, step task#5.
  AWS: Smithy: BatchDetectSyntax(TextList required, CustomerInputStringList @length min 1, sensitive; LanguageCode: SyntaxLanguageCode required) -> ResultList: ListOfDetectSyntaxResult (required) + ErrorList (required); errors as in cause 2. SyntaxToken = {TokenId, Text @length min 1, BeginOffset, EndOffset, PartOfSpeech: PartOfSpeechTag}; PartOfSpeechTag = {Tag: PartOfSpeechTagType, Score 'The confidence that Amazon Comprehend has that the part of speech was correctly identified.'}. The score is the tagger's own per-token confidence: unambiguous tokens come back at exactly full certainty and ambiguous ones measurably lower, so the member distinguishes tokens within one document.
  Emulator: twenty-nine tokens across the batch's three documents diverge in $.ResultList[i].SyntaxTokens[j].PartOfSpeech.Score while every token's Text, TokenId, BeginOffset, EndOffset and - for this step - Tag match, so only the scorer is at fault here. The overwhelming majority of the diverging tokens are recorded at EXACTLY 1.0 and are returned as near-1.0 literals just below it, all inside a band roughly 0.0001 wide; the few tokens the recording reports just under full certainty are also pulled into that same band. The tokens are therefore indistinguishable by confidence on the emulator where AWS separates 'certain' from 'nearly certain'.
  Why: a client that treats exact 1.0 as 'no need to check' and ranks the remainder by tagging confidence to build a review queue gets a queue derived from the emulator's literal table rather than from the text - on the emulator NO token is fully certain, so either everything is queued or the ranking is noise.
  Fix: the shared part-of-speech scorer behind BatchDetectSyntax/DetectSyntax - emit the tagger's own confidence per token, preserving exact full certainty where the tagger is certain, and remove the near-1.0 literal fallback in the response builder.
  Traces: comprehend-batch-detect-suite#task#5.

In all four causes the recorded float literals quoted under Evidence are THIS recording's values for ITS OWN input texts and are NOT themselves the requirement. The requirement is the convention: exactly one confidence per detection, computed from that detection in the document being reported on; identical between the batch fan-out and the single-document path for the same text; a normalised SentimentScore per document concentrated on that document's reported Sentiment with per-document residuals; exact full certainty preserved where the detector is certain; and never a float literal, band or epsilon that recurs across unrelated detections, documents, members or operations, nor a value that inverts the ordering AWS reports between siblings or between documents of one batch. HTTP status 200, the absence of any error code or error message, the ResultList/ErrorList/Index envelope and all non-confidence annotation content are already correct and must stay correct.

## Evidence
All four clusters: expected HTTP 200, got HTTP 200; replay verdict 'mismatch'; NO error code and NO error message involved; stub_path EMPTY and owned_by EMPTY for every cluster; affected_count 1 each. Cluster keys are service=comprehend|<operation>|status=200->200|keys=<the confidence members below>.

Cause 1 - comprehend-batch-detect-suite#task#1, BatchDetectDominantLanguage (every LanguageCode matches):
  $.ResultList[0].Languages[0].Score: expected 0.9994072318077089, got 0.9755973219871521
  $.ResultList[1].Languages[0].Score: expected 0.973076343536377,  got 0.9782581329345703
  $.ResultList[2].Languages[0].Score: expected 0.9928982257843018, got 0.9743808507919312
  -> recorded ranking doc0 > doc2 > doc1; returned ranking doc1 > doc0 > doc2 (fully reordered). Recorded spread ~0.026; returned spread ~0.004.

Cause 2 - comprehend-batch-detect-suite#task#3, BatchDetectKeyPhrases (all phrase Text/BeginOffset/EndOffset match):
  $.ResultList[0].KeyPhrases[0].Score: expected 0.999966561794281,  got 0.999879002571106
  $.ResultList[0].KeyPhrases[1].Score: expected 0.9999895691871644, got 0.9998406767845154
  $.ResultList[1].KeyPhrases[0].Score: expected 0.9998527765274048, got 0.9999264478683472
  $.ResultList[2].KeyPhrases[0].Score: expected 0.9999842643737792, got 0.999926745891571
  $.ResultList[2].KeyPhrases[1].Score: expected 0.9115143418312072, got 0.9998884797096252   <-- the one moderately-confident phrase returned near-certain (~0.09 overstated)
  $.ResultList[2].KeyPhrases[2].Score: expected 0.999948501586914,  got 0.9998291730880737
  -> all six returned values inside ~0.99983-0.99993; recorded set spans 0.9115-0.99999.

Cause 3 - comprehend-batch-detect-suite#task#4, BatchDetectSentiment (every per-document Sentiment enum matches; all twelve members diverge):
  doc 0: $.ResultList[0].SentimentScore.Mixed:    expected 0.893014132976532,            got 0.7340294122695923      (dominant diluted ~0.159)
         $.ResultList[0].SentimentScore.Neutral:  expected 0.0034317385870963335,        got 0.10584022104740143     (~31x the recorded mass)
         $.ResultList[0].SentimentScore.Positive: expected 0.1019948422908783,           got 0.16011428833007812
         $.ResultList[0].SentimentScore.Negative: expected 0.0015593204880133271,        got 1.6068237528088503e-05  (~97x LOW)
  doc 1: $.ResultList[1].SentimentScore.Negative: expected 0.9998328685760498,           got 0.9781676530838013      (dominant diluted ~0.022)
         $.ResultList[1].SentimentScore.Neutral:  expected 4.58155082014855e-05,         got 0.021805059164762497    (~476x the recorded mass)
         $.ResultList[1].SentimentScore.Positive: expected 7.088874554028735e-05,        got 1.5489227735088207e-05
         $.ResultList[1].SentimentScore.Mixed:    expected 5.03755800309591e-05,         got 1.1793676094384864e-05
  doc 2: $.ResultList[2].SentimentScore.Neutral:  expected 0.9963847398757936,           got 0.9998676180839539
         $.ResultList[2].SentimentScore.Positive: expected 0.0027404760476201773,        got 5.315420276019722e-05   (~52x LOW)
         $.ResultList[2].SentimentScore.Negative: expected 0.0008524285512976348,        got 5.274427167023532e-05   (~16x LOW)
         $.ResultList[2].SentimentScore.Mixed:    expected 2.23561091843294e-05,         got 2.647422115842346e-05
  -> doc 2's Negative (5.274e-05) and Positive (5.315e-05) come back at essentially the same epsilon despite recorded values a factor of 3 apart: a pooled literal, not a per-document computation.

Cause 4 - comprehend-batch-detect-suite#task#5, BatchDetectSyntax (every Text/TokenId/BeginOffset/EndOffset/Tag matches; 29 tokens diverge across the three documents):
  $.ResultList[0].SyntaxTokens[0].PartOfSpeech.Score: expected 1.0,                got 0.9999692440032959
  $.ResultList[0].SyntaxTokens[1].PartOfSpeech.Score: expected 1.0,                got 0.9999849796295166
  $.ResultList[0].SyntaxTokens[4].PartOfSpeech.Score: expected 0.9999988079071044, got 0.9999721646308899
  $.ResultList[0].SyntaxTokens[9].PartOfSpeech.Score: expected 1.0,                got 0.9999313950538635
  $.ResultList[1].SyntaxTokens[0].PartOfSpeech.Score: expected 1.0,                got 0.9999273419380188
  $.ResultList[1].SyntaxTokens[1].PartOfSpeech.Score: expected 0.9999998807907104, got 0.9999430775642395
  $.ResultList[1].SyntaxTokens[3].PartOfSpeech.Score: expected 0.999995231628418,  got 0.999988853931427
  ... 29 tokens in total across $.ResultList[0..2].SyntaxTokens[*].PartOfSpeech.Score
  -> nearly every diverging token is recorded at EXACTLY 1.0 and returned in a band roughly 0.99993-0.99999: exact full certainty is never emitted.

Pooling signature across the bundle: the diverging members are confined to Score / SentimentScore while every sibling member that identifies WHAT was detected (LanguageCode, KeyPhrase Text and offsets, SyntaxToken Text/TokenId/offsets/Tag, the Sentiment enum) matches; the returned confidences bunch into narrow bands, repeat an epsilon magnitude across unrelated members, never reach exact 1.0, and invert the recorded ordering in causes 1 and 2. These are properties of the emulator's table, not of any submitted text.

## Steps to Reproduce
1. Clone the repo, boot the emulator from the checkout and replay the wire corpus (replay_wire_corpus). Fixture comprehend-batch-detect-suite replays with no blocked and no errored step; replay reports stub_path EMPTY and owned_by EMPTY for all four steps below (steps task#2 and task#6 of the same fixture are owned by other open issues and are NOT part of this bundle).
2. Cause 1: comprehend-batch-detect-suite step task#1 - BatchDetectDominantLanguage over the fixture's three-document TextList. Confirm HTTP 200, three ResultList entries with correct Index and an empty ErrorList, and every LanguageCode matching. Then read $.ResultList[0..2].Languages[0].Score: all three diverge, land inside a ~0.004 band, and rank the three documents in a different order than the recording (the recorded least-confident document comes back the most confident).
3. Cause 2: comprehend-batch-detect-suite step task#3 - BatchDetectKeyPhrases over the same TextList. Confirm every KeyPhrase Text/BeginOffset/EndOffset matches, then read $.ResultList[*].KeyPhrases[*].Score: six diverge and $.ResultList[2].KeyPhrases[1].Score comes back ~0.99989 against a recorded ~0.9115, so the document's one weak phrase is indistinguishable from its near-certain siblings. Apply any threshold between 0.92 and 0.999 and confirm the phrase is kept on the emulator and dropped against the recording.
4. Cause 3: comprehend-batch-detect-suite step task#4 - BatchDetectSentiment over the same TextList. Confirm each document's Sentiment enum matches, then read all four $.ResultList[i].SentimentScore members for i=0,1,2: every one of the twelve diverges. Check that each document's dominant member is diluted, that the mass reappears in a member the recording reports as negligible (~31x on doc 0, ~476x on doc 1), that real residuals collapse into an epsilon band around 5e-05 (~97x low on doc 0, ~52x and ~16x low on doc 2), and that doc 2's Negative and Positive come back at nearly the same epsilon despite recorded values a factor of 3 apart.
5. Cause 4: comprehend-batch-detect-suite step task#5 - BatchDetectSyntax over the same TextList. Confirm every SyntaxToken Text/TokenId/BeginOffset/EndOffset/Tag matches, then read $.ResultList[*].SyntaxTokens[*].PartOfSpeech.Score for all 29 diverging tokens: the tokens recorded at exactly 1.0 all come back inside a near-1.0 band just below it, so no token is reported fully certain.
6. After the fix, re-replay ALL FOUR steps - comprehend-batch-detect-suite#task#1, #task#3, #task#4 and #task#5 - not only the representative task#1. Every DominantLanguage.Score, KeyPhrase.Score, SentimentScore member and PartOfSpeech.Score must match, with HTTP 200, no error, and the ResultList/ErrorList/Index envelope and all non-confidence annotation content unchanged.
