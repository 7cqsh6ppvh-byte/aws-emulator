Issue-Source: trace-sweep-divergence
Issue-Trace: comprehend-batch-detect-suite
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: comprehend-batch-detect-suite comprehend-batch-key-phrases-whole-call-refusals comprehend-batch-syntax-whole-call-refusals comprehend-detect-suite-single-document
Issue-Shape-Id: com.amazonaws.comprehend#Comprehend_20171127
Issue-Key: comprehend|BatchDetectDominantLanguage|2xx->2xx|$.ResultList[*].Languages[*].Score
Issue-Key: comprehend|BatchDetectKeyPhrases|2xx->2xx|$.ResultList[*].KeyPhrases[*].Score
Issue-Key: comprehend|BatchDetectSentiment|2xx->2xx|$.ResultList[*].SentimentScore.Mixed
Issue-Key: comprehend|BatchDetectSentiment|2xx->2xx|$.ResultList[*].SentimentScore.Negative
Issue-Key: comprehend|BatchDetectSentiment|2xx->2xx|$.ResultList[*].SentimentScore.Neutral
Issue-Key: comprehend|BatchDetectSentiment|2xx->2xx|$.ResultList[*].SentimentScore.Positive
Issue-Key: comprehend|BatchDetectSyntax|2xx->2xx|$.ResultList[*].SyntaxTokens[*].PartOfSpeech.Score
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].MentionSentiment.SentimentScore.Mixed
Issue-Related: 20261201T082840Z-comprehend-annotation-content-ignores-the-submitted-text-part.md
Issue-Commit: 27a450e7d8be4467fa4eda103f11a7109b8dd402

# Comprehend batch and targeted inference responses are synthesized from constant pools instead of the submitted text (7 causes)

> _Note: this issue was identified against the code base at commit `27a450e7d8be4467fa4eda103f11a7109b8dd402`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchDetectDominantLanguage

## Description
SEVEN net-new root causes in the comprehend crate's synchronous in-process inference engine - the shared layer behind the BatchDetect* fan-out and the single-document Detect* handlers. Every one of the seven steps answers HTTP 200 exactly as recorded, with NO error code and NO error message, and the response envelope is correct (ResultList/ErrorList, per-document Index, token/phrase/entity counts). The divergence is in the CONTENT of the annotations: confidence members are filled from a per-shape/per-type constant pool rather than computed from the detection being reported, part-of-speech tags are defaulted instead of decided from the word, and key-phrase and mention spans are re-derived or clamped instead of being the span the detector found. The shared signature of one pool is visible across the causes: identical float literals recur for unrelated detections, documents and even for different members of the same distribution (e.g. 4.999999873689376e-05 is returned for BOTH SentimentScore.Negative and SentimentScore.Positive of one document, 0.9999998211860657 is returned for every diverging token of one syntax document, 0.9999966621398926 recurs across unrelated syntax tokens), and values from unrelated documents bunch into one narrow band so the ranking AWS reports inverts. A fixer must close all SEVEN causes.

PRIOR ART (named, NOT covering): 20261201T082840Z-comprehend-inference-confidences-are-synthesized-from-a-shared.md and 20261201T082840Z-comprehend-annotation-content-ignores-the-submitted-text-part.md are OPEN and describe the same component, but replay reports owned_by EMPTY for all seven steps below - their Issue-Trace-Ids carry bare fixture ids with no '#step' half, so those causes were never bound to a replay key and are NOT covered here. 20261127T063924Z-comprehend-batchdetect-confidence-scores-are-synthesized-per-shape.md is OPEN and owns other steps of fixture comprehend-batch-detect-suite only. stub_path is empty for all seven steps, so none is blocked by an unimplemented operation.

Cause 1 of 7: BatchDetectDominantLanguage returns language confidences that do not come from the documents, collapsing three documents into one narrow band and inverting their ranking. Fixture comprehend-batch-detect-suite, step task#1.
  AWS: Smithy: BatchDetectDominantLanguage(TextList required, CustomerInputStringList @length min 1, sensitive) -> ResultList: ListOfDetectDominantLanguageResult (required) + ErrorList: BatchItemErrorList (required); errors BatchSizeLimitExceededException / InvalidRequestException / TextSizeLimitExceededException (400), InternalServerException (500). DominantLanguage = {LanguageCode (RFC 5646), Score 'The level of confidence that Amazon Comprehend has in the accuracy of the detection'}. The batch form is a fan-out: document i's Languages[0].Score must be the value single-document DetectDominantLanguage would return for that text, so documents giving different amounts of evidence for their language come back at visibly different confidences.
  Emulator: all three documents' $.ResultList[i].Languages[0].Score diverge while every LanguageCode matches. The returned values fall inside a band roughly 0.003 wide, where the recording spreads them over ~0.026, and the relative order of the three documents is not preserved - the document AWS is most confident about is returned as the least confident of the three.
  Why: language-routing clients gate on Languages[0].Score ('auto-translate above the threshold, otherwise queue for review') and compare the score between documents of a batch to pick which to trust. A pool-sourced confidence routes documents to the wrong branch and makes cross-document comparison meaningless.
  Fix: the BatchDetectDominantLanguage handler's language scorer in the comprehend crate - compute one confidence per document from that document's text through the same path the single-document handler uses, instead of filling DominantLanguage.Score from a table in the response builder.
  Traces: comprehend-batch-detect-suite#task#1.

Cause 2 of 7: BatchDetectKeyPhrases scores extracted phrases from the pool, so a phrase AWS reports as only moderately confident comes back near-certain and the within-document ranking of phrases is lost. Fixture comprehend-batch-detect-suite, step task#3.
  AWS: Smithy: BatchDetectKeyPhrases(TextList required, sensitive; LanguageCode required) -> ResultList: ListOfDetectKeyPhrasesResult (required) + ErrorList (required); errors BatchSizeLimitExceededException / InvalidRequestException / TextSizeLimitExceededException / UnsupportedLanguageException (400), InternalServerException (500). KeyPhrase = {Score 'The level of confidence that Amazon Comprehend has in the accuracy of the detection', Text 'The text of a key noun phrase' @length min 1, BeginOffset, EndOffset}. Score is the extractor's confidence in THAT phrase, so a weakly evidenced phrase is reported materially lower than a strong one in the same document.
  Emulator: six $.ResultList[*].KeyPhrases[*].Score values across the three documents diverge while all phrase Text and offsets of this step match. Every returned value lands in a narrow near-1.0 band: the phrase the recording reports well below its siblings is returned at essentially the same near-certain value as them, so the document no longer has a least-confident phrase, and several phrases are returned above siblings the recording ranks higher.
  Why: key-phrase consumers threshold Score to drop noise and rank by Score to choose the phrases to index or display. Flattening every phrase to near-certainty makes the threshold a no-op on the emulator and changes which phrases a document contributes downstream.
  Fix: the BatchDetectKeyPhrases handler's phrase scorer - derive each KeyPhrase.Score from that phrase's own evidence in that document, not from a shape-keyed constant.
  Traces: comprehend-batch-detect-suite#task#3.

Cause 3 of 7: BatchDetectSentiment returns a SentimentScore distribution that is not the document's - mass leaks between members, the dominant member is diluted, and one literal is reused for two different members of the same distribution. Fixture comprehend-batch-detect-suite, step task#4.
  AWS: Smithy: BatchDetectSentiment(TextList required, sensitive; LanguageCode required) -> ResultList: ListOfDetectSentimentResult (required) + ErrorList (required); errors as for BatchDetectKeyPhrases. SentimentScore = {Positive, Negative, Neutral, Mixed}, each documented 'The level of confidence that Amazon Comprehend has in the accuracy of its detection of the <SENTIMENT> sentiment'. The four members form ONE distribution for the document, concentrated on the reported Sentiment, with residual members at mutually distinct magnitudes that can span several orders.
  Emulator: all twelve members of the three documents diverge. In document 0 the dominant member is diluted by ~0.16 while roughly thirty times the recorded mass appears in another member and a residual drops two orders of magnitude; in document 2 the SAME literal 4.999999873689376e-05 is returned for both Negative and Positive and the Mixed member is returned as exactly half of it - a value pair generated by a floor/epsilon rule, not by a classifier. The reported Sentiment and the envelope match.
  Why: clients branch on the whole distribution, not only on Sentiment ('ambiguous if a second sentiment exceeds 0.05', 'confident only above 0.99', log-scale comparison of residuals). Diluting the dominant member flips a decisive verdict to ambiguous, and emitting one shared literal for two members makes unrelated sentiments compare as equally likely and makes residual comparison meaningless.
  Fix: the BatchDetectSentiment handler's sentiment scorer - one normalised distribution computed per document, concentrated on the reported Sentiment, with residual members derived from that document rather than from floor constants shared across members and documents.
  Traces: comprehend-batch-detect-suite#task#4.

Cause 4 of 7: BatchDetectSyntax returns part-of-speech confidences drawn from a handful of recurring near-1.0 literals, so the tagger's per-token certainty - including the tokens AWS reports as fully certain - is not reproduced. Fixture comprehend-batch-detect-suite, step task#5.
  AWS: Smithy: BatchDetectSyntax(TextList required, sensitive; LanguageCode: SyntaxLanguageCode required) -> ResultList: ListOfDetectSyntaxResult (required) + ErrorList (required); errors as above. SyntaxToken = {TokenId, Text @length min 1, BeginOffset, EndOffset, PartOfSpeech: PartOfSpeechTag}; PartOfSpeechTag = {Tag: PartOfSpeechTagType (ADJ, ADP, ADV, AUX, CONJ, CCONJ, DET, INTJ, NOUN, NUM, O, PART, PRON, PROPN, PUNCT, SCONJ, SYM, VERB), Score 'The confidence that Amazon Comprehend has that the part of speech was correctly identified'}. The score is the tagger's own confidence for that token: unambiguous tokens come back at full certainty and ambiguous ones measurably lower, so the value distinguishes tokens.
  Emulator: twenty-nine tokens across the three documents diverge in $.ResultList[*].SyntaxTokens[*].PartOfSpeech.Score while all token Text, TokenId, offsets and Tag values of this step match. The returned values are a small set of literals (the same 0.9999966621398926 is returned for several unrelated tokens of one document, and other tokens share further near-1.0 literals) where the recording reports full certainty for most tokens and distinct lower values for the ones the tagger is less sure of - i.e. the member is filled per shape rather than per token.
  Why: a client that ranks tokens by tagging confidence to find the ones needing review, or that treats full certainty as 'no need to check', gets a ranking derived from the emulator's literal table instead of from the text, so the set of tokens it reviews is unrelated to the set AWS would flag.
  Fix: the BatchDetectSyntax handler's part-of-speech scorer - emit the tagger's own per-token confidence for each token, removing the recurring-literal fallback in the response builder.
  Traces: comprehend-batch-detect-suite#task#5.

Cause 5 of 7: BatchDetectKeyPhrases clamps a phrase span to the end of the document instead of the phrase boundary, changes its Text accordingly, and segments the document into a different set of phrases. Fixture comprehend-batch-key-phrases-whole-call-refusals, step task#1.
  AWS: Smithy: BatchDetectKeyPhrases as in cause 2. KeyPhrase.BeginOffset is 'The zero-based offset from the beginning of the source text to the first character in the key phrase' and EndOffset the offset to its last character; Text is 'The text of a key noun phrase'. A key phrase is a bounded noun phrase: its span ends where the phrase ends, never where the document ends, Text is exactly the substring that span delimits, and a document yields one KeyPhrase per phrase the extractor finds - a long repetitive document still yields bounded phrases, not one document-sized phrase.
  Emulator: for the long repetitive document, $.ResultList[1].KeyPhrases[0].EndOffset is returned as the document length rather than the recorded phrase boundary, $.ResultList[1].KeyPhrases[0].Text is correspondingly the whole repeated run instead of the bounded phrase, and $.ResultList[1].KeyPhrases[1] differs in presence/content so the document is segmented into a different number of phrases. The phrase Scores diverge alongside, with the recorded mid-confidence phrase returned as near-certain.
  Why: key phrases are consumed by slicing the document at BeginOffset/EndOffset to index or highlight the phrase. A span clamped to the document end highlights the entire document, makes every per-phrase index entry identical, and changes how many phrases the document contributes - so offsets and counts built against the emulator do not transfer to AWS.
  Fix: the BatchDetectKeyPhrases handler's phrase segmenter - bound each phrase at the noun-phrase boundary the extractor found, take Text from exactly that span, and emit one KeyPhrase per extracted phrase instead of clamping a span to the document length.
  Traces: comprehend-batch-key-phrases-whole-call-refusals#task#1.

Cause 6 of 7: BatchDetectSyntax confuses NOUN and PROPN in both directions and simultaneously pins every diverging token's confidence to one shared literal, exactly where AWS reports the tagger is barely sure. Fixture comprehend-batch-syntax-whole-call-refusals, step task#1.
  AWS: Smithy: BatchDetectSyntax as in cause 4. PROPN and NOUN are distinct members of PartOfSpeechTagType and are decided by the token's form and its sentence context; PartOfSpeechTag.Score reports the tagger's confidence in that decision, so a document of ambiguous tokens comes back with low, mutually different scores.
  Emulator: dozens of tokens diverge in $.ResultList[*].SyntaxTokens[*].PartOfSpeech. (i) Tag: tokens AWS tags PROPN are returned NOUN and tokens AWS tags NOUN are returned PROPN - the confusion runs BOTH ways, so this is not one missing capitalisation rule but a classifier that is not consulted. (ii) Score: every diverging token of that document is returned as the single literal 0.9999998211860657, including tokens the recording reports in the 0.54-0.73 range, and the other document returns a second shared literal; the emulator therefore claims near-absolute certainty precisely where AWS reports the tag is barely better than a guess.
  Why: PROPN vs NOUN is the distinction indexing and named-entity pipelines key on, so flipping it mislabels names as common nouns and vice versa, and because the wrong tag is a legal enum member nothing in the response signals it. Pinning Score to one literal removes the only 'the tagger was unsure here' signal, so a low-confidence review queue is empty on the emulator while on AWS it would hold most of this document.
  Fix: the shared part-of-speech tagger and its scorer behind BatchDetectSyntax/DetectSyntax - decide NOUN vs PROPN from the token in context, and emit the tagger's own per-token confidence instead of one constant per document.
  Traces: comprehend-batch-syntax-whole-call-refusals#task#1.

Cause 7 of 7: DetectTargetedSentiment misanchors entity mentions - mention spans point at a different span of the document, carry that other span's Text and Type, GroupScore saturates to the literal 1.0, and the mention sentiment distribution comes from the pool. Fixture comprehend-detect-suite-single-document, step task#7.
  AWS: Smithy: DetectTargetedSentiment(Text required @length min 1 sensitive, LanguageCode required) -> Entities: ListOfTargetedSentimentEntities; errors InvalidRequestException / TextSizeLimitExceededException / UnsupportedLanguageException (400), InternalServerException (500). TargetedSentimentMention = {Score 'Model confidence that the entity is relevant. Value range is zero to one, where one is highest confidence', GroupScore 'The confidence that all the entities mentioned in the group relate to the same entity', Text 'The text in the document that identifies the entity' @length min 1, Type: TargetedSentimentEntityType, MentionSentiment, BeginOffset 'The offset into the document text where the mention begins', EndOffset}. BeginOffset/EndOffset must delimit exactly the Text reported for that mention in the submitted document, Type must classify that span, and GroupScore is the grouping model's own confidence.
  Emulator: mentions from entity index 2 onward are anchored at different offsets than recorded and carry a different Text and a Type belonging to the WRONG span (an unrelated earlier span of the same document is reported in place of the intended mention), so the response attaches sentiment to the wrong entity. GroupScore is returned as the exact literal 1.0 where the recording reports a value below it. The MentionSentiment.SentimentScore members of entities 0-4 diverge with the same pool signature as cause 3: members the recording reports as exactly 0.0 come back as small shared epsilon literals (one value and exactly half of it recurring across different members and mentions), and in one mention roughly a third of the distribution's mass is moved into a member the recording reports as negligible.
  Why: targeted sentiment is consumed by slicing the document at BeginOffset/EndOffset to show 'what was said about X'. Misanchored mentions highlight the wrong text and attribute sentiment to the wrong entity, silently - nothing in the response signals it. A GroupScore pinned to 1.0 asserts that all mentions certainly belong to one entity, suppressing the ambiguity AWS reports, and a pooled mention distribution breaks any per-mention threshold.
  Fix: the DetectTargetedSentiment handler's mention extractor and its scorer - emit one mention per occurrence found, with BeginOffset/EndOffset and Text taken from that span in the submitted document and Type from that span's classification; emit the grouping model's GroupScore and a mention sentiment distribution computed from the mention, not constants.
  Traces: comprehend-detect-suite-single-document#task#7.

In all seven causes the recorded numbers, tags, strings and offsets quoted under Evidence are THIS recording's values for ITS OWN input texts and are not themselves the requirement. The requirement is the convention: one confidence per detection, computed from that detection in the document being reported on and identical between the batch fan-out and the single-document path for the same text; a normalised SentimentScore concentrated on the reported Sentiment with per-document residuals and no literal shared between members; a part-of-speech Tag decided from the token in its sentence (no NOUN/PROPN default) with the tagger's own per-token confidence; key-phrase and mention spans bounded at the span the detector found, with Text exactly that substring and one detection per occurrence; and never a float literal that recurs across unrelated detections, documents, members or operations. HTTP status 200, the absence of any error code or error message, and the response envelope are already correct and must stay correct.

## Evidence
All seven steps: expected HTTP 200, got HTTP 200; replay verdict 'mismatch'; no error code and no error message involved; stub_path EMPTY and owned_by EMPTY for each cluster.

Cause 1 - comprehend-batch-detect-suite#task#1, BatchDetectDominantLanguage (LanguageCodes all match):
  $.ResultList[0].Languages[0].Score: expected 0.9994072318077089, got 0.9755973219871521
  $.ResultList[1].Languages[0].Score: expected 0.973076343536377, got 0.9782581329345703
  $.ResultList[2].Languages[0].Score: expected 0.9928982257843018, got 0.9743808507919312
  Recorded ranking doc0 > doc2 > doc1; returned ranking doc1 > doc0 > doc2, all three inside a 0.0039-wide band.

Cause 2 - comprehend-batch-detect-suite#task#3, BatchDetectKeyPhrases (phrase Text/offsets match):
  $.ResultList[0].KeyPhrases[0].Score: expected 0.999966561794281, got 0.999886691570282
  $.ResultList[0].KeyPhrases[1].Score: expected 0.9999895691871644, got 0.9998725056648254
  $.ResultList[1].KeyPhrases[0].Score: expected 0.9998527765274048, got 0.9999394416809082
  $.ResultList[2].KeyPhrases[0].Score: expected 0.9999842643737792, got 0.9999379515647888
  $.ResultList[2].KeyPhrases[1].Score: expected 0.9115143418312072, got 0.9998980164527893  <-- mid-confidence phrase returned near-certain
  $.ResultList[2].KeyPhrases[2].Score: expected 0.999948501586914, got 0.9998316764831543

Cause 3 - comprehend-batch-detect-suite#task#4, BatchDetectSentiment (all 12 members of 3 documents):
  doc0 Mixed: expected 0.893014132976532, got 0.7340300679206848 (dominant member diluted)
  doc0 Neutral: expected 0.0034317385870963335, got 0.10584022104740143 (~31x the recorded mass)
  doc0 Positive: expected 0.1019948422908783, got 0.16011428833007812
  doc0 Negative: expected 0.0015593204880133271, got 1.5390874978038482e-05 (two orders low)
  doc1 Negative: expected 0.9998328685760498, got 0.9781693816184998; doc1 Neutral: expected 4.58155082014855e-05, got 0.021805059164762497; doc1 Positive: expected 7.088874554028735e-05, got 1.4492447007796727e-05; doc1 Mixed: expected 5.03755800309591e-05, got 1.1055056347686332e-05
  doc2 Negative: expected 0.0008524285512976348, got 4.999999873689376e-05
  doc2 Positive: expected 0.0027404760476201773, got 4.999999873689376e-05  <-- SAME literal as Negative
  doc2 Mixed: expected 2.23561091843294e-05, got 2.499999936844688e-05 (exactly half that literal)
  doc2 Neutral: expected 0.9963847398757936, got 0.999875009059906

Cause 4 - comprehend-batch-detect-suite#task#5, BatchDetectSyntax (29 tokens; Text/TokenId/offsets/Tag all match):
  $.ResultList[0].SyntaxTokens[0].PartOfSpeech.Score: expected 1.0, got 0.9999966621398926
  $.ResultList[0].SyntaxTokens[2].PartOfSpeech.Score: expected 1.0, got 0.9999966621398926  <-- same literal
  $.ResultList[0].SyntaxTokens[5].PartOfSpeech.Score: expected 1.0, got 0.9999966621398926  <-- same literal again
  $.ResultList[0].SyntaxTokens[4].PartOfSpeech.Score: expected 0.9999988079071044, got 0.9999966621398926
  $.ResultList[0].SyntaxTokens[1]/[3]/[6]/[7]/[8]/[9], $.ResultList[1].SyntaxTokens[0..8] and $.ResultList[2].SyntaxTokens[0..9] diverge the same way (recorded 1.0 or distinct near-1.0 values, returned as members of a small recurring literal set)

Cause 5 - comprehend-batch-key-phrases-whole-call-refusals#task#1, BatchDetectKeyPhrases:
  $.ResultList[1].KeyPhrases[0].EndOffset: expected 4949, got 5000 (span clamped to document length)
  $.ResultList[1].KeyPhrases[0].Text: expected the bounded recorded phrase, got the whole repeated 'river stone ...' run that the clamped span delimits
  $.ResultList[1].KeyPhrases[1]: diverges in presence/content - the document is segmented into a different set of phrases
  $.ResultList[1].KeyPhrases[0].Score: expected 0.8039007782936096, got 0.9999977350234985
  $.ResultList[0].KeyPhrases[0].Score: expected 0.9999857544898988, got 0.9999264478683472; $.ResultList[0].KeyPhrases[1].Score: expected 0.9999053478240968, got 0.9997475743293762

Cause 6 - comprehend-batch-syntax-whole-call-refusals#task#1, BatchDetectSyntax (tag confusion BOTH ways plus one shared score literal):
  $.ResultList[1].SyntaxTokens[0].PartOfSpeech.Tag: expected 'PROPN', got 'NOUN'
  $.ResultList[1].SyntaxTokens[6].PartOfSpeech.Tag: expected 'NOUN', got 'PROPN'
  (further Tag mismatches on tokens 10, 13, 17, 18, 23, 24, 25, 28, 29, 33, 36, 40, 41, 44, 45, 46, 55, 57, 63, 67, 68, 69, 70 of the same document)
  $.ResultList[1].SyntaxTokens[0].PartOfSpeech.Score: expected 0.7270651459693909, got 0.9999998211860657
  $.ResultList[1].SyntaxTokens[6].PartOfSpeech.Score: expected 0.5669102072715759, got 0.9999998211860657
  $.ResultList[1].SyntaxTokens[1..70].PartOfSpeech.Score: every diverging token returns the SAME literal 0.9999998211860657 (recorded range ~0.54-0.98)
  $.ResultList[0].SyntaxTokens[0].PartOfSpeech.Score: expected 0.9574857354164124, got 0.9999974966049194; [1] expected 0.999964475631714, got 0.9999974966049194 (second shared literal)

Cause 7 - comprehend-detect-suite-single-document#task#7, DetectTargetedSentiment:
  $.Entities[2].Mentions[0].BeginOffset: expected 196, got 150
  $.Entities[2].Mentions[0].EndOffset: expected 218, got 162
  $.Entities[2].Mentions[0].Text and .Type diverge accordingly (the returned span is an unrelated earlier span of the same document and the Type classifies that span, not the recorded mention)
  $.Entities[2].Mentions[0].GroupScore: expected 0.9999629855155944, got 1.0 (saturated literal)
  $.Entities[3].Mentions[0] and $.Entities[4].Mentions[0] BeginOffset/EndOffset/Text/Type diverge the same way
  $.Entities[0].Mentions[0].MentionSentiment.SentimentScore.Neutral: expected 0.9999979734420776, got 0.6901576519012451; .Positive: expected 9.999999974752427e-07, got 0.3097713887691498 (a third of the mass moved)
  $.Entities[1].Mentions[0].MentionSentiment.SentimentScore.Negative: expected 0.0, got 2.499999936844688e-05; .Mixed: expected 0.0, got 1.249999968422344e-05 (epsilon literal and exactly half of it)
  $.Entities[2].Mentions[0].MentionSentiment.SentimentScore.Negative: expected 0.0, got 2.9999999242136255e-05; .Mixed: expected 0.0, got 1.4999999621068127e-05 (same half-pair pattern)
  $.Entities[0].Mentions[0].Score: expected 0.9986129999160768, got 0.9581864476203918; $.Entities[1].Mentions[0].Score: expected 0.9999549984931946, got 0.7968154549598694

Cross-cause signature of ONE shared pool: 4.999999873689376e-05 is returned for two DIFFERENT members of one BatchDetectSentiment distribution (cause 3) and the same epsilon/half-epsilon pairing reappears in DetectTargetedSentiment's mention distributions (cause 7); 0.9999966621398926 recurs across unrelated syntax tokens (cause 4) and 0.9999998211860657 is returned for every diverging token of one document (cause 6); GroupScore is the exact literal 1.0 (cause 7). These literals are properties of the emulator's table, not of any submitted text.

## Steps to Reproduce
1. Clone the repo, boot the emulator from the checkout and replay the wire corpus (replay_wire_corpus). Fixtures comprehend-batch-detect-suite, comprehend-batch-key-phrases-whole-call-refusals, comprehend-batch-syntax-whole-call-refusals and comprehend-detect-suite-single-document all replay with no blocked and no errored step; replay reports stub_path empty and owned_by EMPTY for every step below.
2. Cause 1: comprehend-batch-detect-suite step task#1 - BatchDetectDominantLanguage over the fixture's three-document TextList. Read $.ResultList[*].Languages[0].Score: all three diverge, land inside a ~0.004-wide band and their ranking inverts, while every LanguageCode matches.
3. Cause 2: same fixture step task#3 - BatchDetectKeyPhrases. Read $.ResultList[*].KeyPhrases[*].Score: six values diverge and the phrase recorded at ~0.91 comes back at ~0.9999, collapsing the spread; phrase Text and offsets match.
4. Cause 3: same fixture step task#4 - BatchDetectSentiment. Read all four SentimentScore members of each document: document 0's dominant member is diluted with mass moved into Neutral/Positive, and document 2 returns the identical literal 4.999999873689376e-05 for Negative AND Positive with Mixed at exactly half of it.
5. Cause 4: same fixture step task#5 - BatchDetectSyntax. Read $.ResultList[*].SyntaxTokens[*].PartOfSpeech.Score: 29 tokens diverge and the same literal (e.g. 0.9999966621398926) is returned for several unrelated tokens; confirm Text/TokenId/offsets/Tag all match so only the scorer is at fault.
6. Cause 5: comprehend-batch-key-phrases-whole-call-refusals step task#1 - BatchDetectKeyPhrases over the long repetitive document. Read $.ResultList[1].KeyPhrases: the first phrase's EndOffset equals the document length (5000) instead of the recorded phrase boundary (4949), its Text is the whole clamped run, and the phrase set for the document differs.
7. Cause 6: comprehend-batch-syntax-whole-call-refusals step task#1 - BatchDetectSyntax. Read $.ResultList[1].SyntaxTokens[*].PartOfSpeech: tokens recorded PROPN come back NOUN and tokens recorded NOUN come back PROPN, and every diverging token's Score is the single literal 0.9999998211860657 even where the recording is in the 0.54-0.73 range.
8. Cause 7: comprehend-detect-suite-single-document step task#7 - DetectTargetedSentiment. Slice the submitted document at $.Entities[2..4].Mentions[0].BeginOffset/EndOffset: the returned spans do not contain the recorded mention text, Text and Type belong to a different span, GroupScore is the literal 1.0, and MentionSentiment.SentimentScore members recorded as 0.0 come back as shared epsilon literals.
9. Re-replay ALL FOUR fixtures after the fix: comprehend-batch-detect-suite#task#1, #task#3, #task#4 and #task#5, comprehend-batch-key-phrases-whole-call-refusals#task#1, comprehend-batch-syntax-whole-call-refusals#task#1 and comprehend-detect-suite-single-document#task#7 must ALL match - not only the representative task#1.
