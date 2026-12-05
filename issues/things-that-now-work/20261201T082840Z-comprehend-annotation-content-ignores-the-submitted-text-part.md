Issue-Source: trace-sweep-divergence
Issue-Trace: comprehend-batch-detect-syntax-batch-size-limit-rejected
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: comprehend-batch-detect-syntax-batch-size-limit-rejected comprehend-batch-syntax-whole-call-refusals comprehend-detect-entities-document-bytes-refusals comprehend-detect-suite-single-document comprehend-batch-key-phrases-whole-call-refusals
Issue-Shape-Id: com.amazonaws.comprehend#Comprehend_20171127
Issue-Key: comprehend|BatchDetectSyntax|2xx->2xx|$.ResultList[*].SyntaxTokens[*].PartOfSpeech.Tag
Issue-Key: comprehend|DetectEntities|2xx->2xx|$.Entities[*].Type
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].BeginOffset
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].EndOffset
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].GroupScore
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].MentionSentiment.SentimentScore.Negative
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].MentionSentiment.SentimentScore.Neutral
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].MentionSentiment.SentimentScore.Positive
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].Score
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].Text
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].Type
Issue-Key: comprehend|BatchDetectKeyPhrases|2xx->2xx|$.ResultList[*].KeyPhrases[*]
Issue-Key: comprehend|BatchDetectKeyPhrases|2xx->2xx|$.ResultList[*].KeyPhrases[*].EndOffset
Issue-Key: comprehend|BatchDetectKeyPhrases|2xx->2xx|$.ResultList[*].KeyPhrases[*].Text
Issue-Related: 20261127T063924Z-comprehend-batchdetect-confidence-scores-are-synthesized-per-shape.md
Issue-Commit: 588bdd263ec28cb545ede40f876f5879ae131af6

# Comprehend annotation content ignores the submitted text: part-of-speech tags, entity types and detection spans (5 causes)

> _Note: this issue was identified against the code base at commit `588bdd263ec28cb545ede40f876f5879ae131af6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
BatchDetectSyntax

## Description
FIVE net-new root causes in the comprehend crate's synchronous-inference ANNOTATION layer - the part that decides WHAT a detection is and WHERE it is, as opposed to how confident the model is. Every step answers HTTP 200 as recorded, with no error code and no error message, and the ResultList/ErrorList envelope is correct, but the emulator returns labels and spans that do not describe the submitted text: part-of-speech tags that default to NOUN regardless of the word, entity and mention types that fall back to OTHER (or are promoted to a type the text does not support), and key-phrase/mention spans that are re-derived instead of being the span the detector found. These are enum- and offset-valued members, so unlike a confidence drift they change the MEANING of the response. A fixer must close all FIVE causes.

PRIOR ART (named, NOT covering): 20261127T063924Z-comprehend-batchdetect-confidence-scores-are-synthesized-per-shape.md is OPEN but owns only four steps of fixture comprehend-batch-detect-suite and is about confidence VALUES; replay reports owned_by EMPTY for all five steps below. The closed issues 20261127T215650Z-comprehend-token-tags-entity-types-and-key-phrase.md, 20261126T023639Z-comprehend-single-document-detectsyntax-and-detecttargetedsentiment-mislabel-tokens.md, 20261125T014337Z-comprehend-detectsyntax-detecttargetedsentiment-and-containspiientities-re-segment-the.md, 20261120T213134Z-comprehend-detecttargetedsentiment-splits-named-mentions-drops-entity-groups.md and 20261029T203023Z-comprehend-synchronous-inference-mistypes-entities-and-scores-toxicity.md are RESOLVED and cover nothing: the defect is live on this commit. stub_path is empty for all five steps, so none is blocked by an unimplemented operation.

Cause 1 of 5: BatchDetectSyntax tags the same token position NOUN in every document of a large batch where AWS tags it VERB - the tagger is not consulting the word, it is defaulting the tag. Fixture comprehend-batch-detect-syntax-batch-size-limit-rejected, step task#1.
  AWS: Smithy: BatchDetectSyntax(TextList required, CustomerInputStringList @length min 1, sensitive; LanguageCode: SyntaxLanguageCode required) -> ResultList: ListOfDetectSyntaxResult (required) + ErrorList (required); errors BatchSizeLimitExceededException / InvalidRequestException / TextSizeLimitExceededException / UnsupportedLanguageException (400), InternalServerException (500). SyntaxToken = {TokenId, Text @length min 1, BeginOffset, EndOffset, PartOfSpeech: PartOfSpeechTag}; PartOfSpeechTag.Tag is PartOfSpeechTagType with values ADJ, ADP, ADV, AUX, CONJ, CCONJ, DET, INTJ, NOUN, NUM, O, PART, PRON, PROPN, PUNCT, SCONJ, SYM, VERB. The tag of a token is a function of that token in its sentence; a verb must be tagged VERB (or AUX), never NOUN.
  Emulator: $.ResultList[i].SyntaxTokens[1].PartOfSpeech.Tag is returned as 'NOUN' for EVERY document i in the batch (all 25 documents diverge identically) where the recording has 'VERB'. The uniformity across every document is the signature: the second token of each document is receiving a positional/default tag rather than the tag of its word. Token Text, TokenId and offsets match.
  Why: a consumer of DetectSyntax uses Tag to build chunks, extract predicates, filter stop-words or feed a downstream parser. Labelling the sentence's verb as a noun makes every such derivation wrong for every document in the batch, and because the wrong tag is a legal enum member the client has no way to notice.
  Fix: the BatchDetectSyntax handler's part-of-speech tagger in the comprehend crate - derive each token's Tag from the token in its sentence context and remove the NOUN fallback/default that is applied when the tagger has no rule for a word.
  Traces: comprehend-batch-detect-syntax-batch-size-limit-rejected#task#1.

Cause 2 of 5: BatchDetectSyntax confuses NOUN and PROPN in both directions and simultaneously returns PartOfSpeech.Score as the exact literal 1.0 for every token of a long document. Fixture comprehend-batch-syntax-whole-call-refusals, step task#1.
  AWS: Smithy: BatchDetectSyntax as in cause 1. PROPN (proper noun) and NOUN are distinct members of PartOfSpeechTagType and are decided by the token's form and context; PartOfSpeechTag.Score is documented as 'The confidence that Amazon Comprehend has that the part of speech was correctly identified' and the tagger reports a per-token residual - the recording's values for this document range from ~0.54 to ~0.96, i.e. the tagger is routinely UNSURE about these tokens.
  Emulator: dozens of tokens across the documents diverge. (i) Tag: tokens AWS tags PROPN are returned NOUN and tokens AWS tags NOUN are returned PROPN - the confusion runs both ways, so this is not one missing capitalisation rule but an unconsulted classifier. (ii) Score: every diverging token's PartOfSpeech.Score is returned as the exact literal 1.0, including tokens the recording reports at ~0.54-0.73 - the emulator claims absolute certainty precisely where AWS reports it is barely more likely than chance.
  Why: PROPN vs NOUN is the distinction named-entity and indexing pipelines key on, so flipping it mislabels names as common nouns and vice versa. Pinning Score to 1.0 removes the only signal a client has for 'the tagger was unsure here' - a review queue driven by low tagging confidence is empty on the emulator while on AWS it would contain most of this document.
  Fix: the shared part-of-speech tagger and its scorer - decide NOUN/PROPN from the token in context, and emit the tagger's own per-token confidence (strictly below 1.0, varying per token) instead of a clamped 1.0.
  Traces: comprehend-batch-syntax-whole-call-refusals#task#1.

Cause 3 of 5: DetectEntities types an organisation entity as OTHER - the type classifier falls back to OTHER instead of the modeled entity type. Fixture comprehend-detect-entities-document-bytes-refusals, step task#1.
  AWS: Smithy: DetectEntities(Text sensitive, LanguageCode, EndpointArn, Bytes, DocumentReaderConfig) -> Entities: ListOfEntities; Entity.Type is EntityType with values PERSON, LOCATION, ORGANIZATION, COMMERCIAL_ITEM, EVENT, DATE, QUANTITY, TITLE, OTHER. OTHER is the type for a detection that matches none of the built-in classes - it is not a placeholder for 'the classifier did not run'. An organisation name must come back as ORGANIZATION.
  Emulator: $.Entities[1].Type is returned as 'OTHER' where the recording has 'ORGANIZATION'. The entity's Text and offsets match and the other entities of the document are typed correctly, so the detection was found and only its classification is wrong.
  Why: clients branch entirely on Type - route ORGANIZATION entities to a company resolver, drop OTHER as noise. An ORGANIZATION demoted to OTHER is silently discarded by the normal client pattern, so the entity disappears from the emulator's output as far as the application is concerned.
  Fix: the DetectEntities handler's entity-type classifier - classify the detected span into EntityType, and stop defaulting to OTHER when no rule matches a span the detector already accepted.
  Traces: comprehend-detect-entities-document-bytes-refusals#task#1.

Cause 4 of 5: DetectTargetedSentiment misanchors entity mentions - mention spans point at the wrong text, carry the wrong mention text and type, and GroupScore saturates to 1.0. Fixture comprehend-detect-suite-single-document, step task#7.
  AWS: Smithy: DetectTargetedSentiment(Text required sensitive, LanguageCode required) -> Entities: ListOfTargetedSentimentEntities; errors InvalidRequestException / TextSizeLimitExceededException / UnsupportedLanguageException (400), InternalServerException (500). TargetedSentimentMention = {Score, GroupScore 'The confidence that all the entities mentioned in the group relate to the same entity', Text 'The text in the document that identifies the entity' @length min 1, Type: TargetedSentimentEntityType (PERSON, LOCATION, ORGANIZATION, FACILITY, BRAND, COMMERCIAL_ITEM, MOVIE, MUSIC, BOOK, SOFTWARE, GAME, PERSONAL_TITLE, EVENT, DATE, QUANTITY, ATTRIBUTE, OTHER), MentionSentiment, BeginOffset 'The offset into the document text where the mention begins', EndOffset}. BeginOffset/EndOffset must delimit exactly the Text reported for that mention in the submitted document.
  Emulator: mentions from entity index 2 onward are anchored at different offsets than recorded and carry a different Text and Type - the mention the recording anchors at one span is returned pointing at an unrelated span of the same document, with a type matching the WRONG span rather than the intended entity. Mention Score and MentionSentiment.SentimentScore members diverge alongside, and GroupScore is returned as the exact literal 1.0 where the recording reports a value below it.
  Why: targeted sentiment is consumed by slicing the document at BeginOffset/EndOffset to show 'what was said about X'. Mentions anchored at the wrong offsets attach sentiment to the wrong entity and highlight the wrong text, which is a silent correctness failure - nothing in the response signals it. A GroupScore pinned to 1.0 additionally asserts that every mention certainly belongs to the same entity, suppressing the ambiguity AWS reports.
  Fix: the DetectTargetedSentiment handler's mention extractor - emit one mention per detected occurrence, with BeginOffset/EndOffset and Text taken from the actual span in the submitted document and Type from that span's classification; emit the grouping model's own GroupScore rather than a constant 1.0.
  Traces: comprehend-detect-suite-single-document#task#7.

Cause 5 of 5: BatchDetectKeyPhrases re-derives key-phrase spans instead of returning the detector's - a phrase is extended to the end of the document, its Text changes with it, and the number of phrases returned for the document differs. Fixture comprehend-batch-key-phrases-whole-call-refusals, step task#1.
  AWS: Smithy: BatchDetectKeyPhrases(TextList required, CustomerInputStringList @length min 1, sensitive; LanguageCode required) -> ResultList: ListOfDetectKeyPhrasesResult + ErrorList; errors BatchSizeLimitExceededException / InvalidRequestException / TextSizeLimitExceededException / UnsupportedLanguageException (400), InternalServerException (500). KeyPhrase = {Score, Text 'The text of a key noun phrase' @length min 1, BeginOffset 'zero-based offset ... to the first character in the key phrase', EndOffset}. A key phrase is a bounded noun phrase: its span ends where the phrase ends, not where the document ends, and a document yields as many phrases as the extractor finds.
  Emulator: for the long repetitive document, $.ResultList[1].KeyPhrases[0].EndOffset is returned as the document's end rather than the recorded phrase boundary, $.ResultList[1].KeyPhrases[0].Text is correspondingly a longer string than the recorded phrase, and $.ResultList[1].KeyPhrases[1] differs in presence - the emulator does not segment the document into the same set of phrases. The phrase Scores of this document diverge too, with the recorded mid-confidence phrase returned as near-certain.
  Why: key phrases are used to index and to highlight: a client slices the document at BeginOffset/EndOffset to show the phrase. A phrase whose span runs to the end of the document highlights the whole document, makes any per-phrase index entry useless, and changes how many phrases a document contributes - so downstream counts and offsets built on the emulator do not transfer to AWS.
  Fix: the BatchDetectKeyPhrases handler's phrase segmenter - bound each phrase at the noun-phrase boundary the extractor found, derive Text from that span, and return one KeyPhrase per extracted phrase rather than clamping a span to the document length.
  Traces: comprehend-batch-key-phrases-whole-call-refusals#task#1.

Across all five causes the recorded strings, tags and offsets quoted under Evidence are THIS recording's values for ITS OWN input texts and are not themselves the requirement. The requirement is the convention: a part-of-speech Tag decided from the token in its sentence (a verb is VERB/AUX, a proper noun is PROPN, with no positional or NOUN default); an Entity/mention Type classified from the span, with OTHER reserved for detections that genuinely match no built-in class; BeginOffset/EndOffset and Text that delimit exactly the span the detector found in the submitted document; one detection per occurrence found; and confidence members (PartOfSpeech.Score, GroupScore) reported by the model rather than pinned to 1.0. HTTP status 200, the absence of any error code or error message, and the response envelope are already correct and must stay correct.

## Evidence
All five steps: expected HTTP 200, got HTTP 200; replay verdict 'mismatch'; no error code and no error message involved; stub_path empty and owned_by EMPTY for each.

Cause 1 - comprehend-batch-detect-syntax-batch-size-limit-rejected#task#1, BatchDetectSyntax (every document in the batch diverges identically):
  $.ResultList[0].SyntaxTokens[1].PartOfSpeech.Tag: expected 'VERB', got 'NOUN'
  $.ResultList[1..24].SyntaxTokens[1].PartOfSpeech.Tag: expected 'VERB', got 'NOUN' (the same mismatch reported for all 25 ResultList entries)
  Token Text/TokenId/BeginOffset/EndOffset and all other tokens match.

Cause 2 - comprehend-batch-syntax-whole-call-refusals#task#1, BatchDetectSyntax (tag confusion in BOTH directions plus saturated scores):
  $.ResultList[1].SyntaxTokens[0].PartOfSpeech.Tag: expected 'PROPN', got 'NOUN'
  $.ResultList[1].SyntaxTokens[6].PartOfSpeech.Tag: expected 'NOUN', got 'PROPN'
  $.ResultList[1].SyntaxTokens[10].PartOfSpeech.Tag: expected 'NOUN', got 'PROPN' (and ~20 further Tag mismatches on tokens 13, 17, 18, 23, 24, 25, 28, 29, 33, 36, 40, 41, 44, 45, 46, 55, 57, 63, 67, 68, 69, 70)
  $.ResultList[1].SyntaxTokens[0].PartOfSpeech.Score: expected 0.7270651459693909, got 1.0
  $.ResultList[1].SyntaxTokens[6].PartOfSpeech.Score: expected 0.5669102072715759, got 1.0
  $.ResultList[1].SyntaxTokens[10].PartOfSpeech.Score: expected 0.544773519039154, got 1.0
  $.ResultList[0].SyntaxTokens[0].PartOfSpeech.Score: expected 0.9574857354164124, got 1.0 (every diverging token in the step returns the literal 1.0)

Cause 3 - comprehend-detect-entities-document-bytes-refusals#task#1, DetectEntities:
  $.Entities[1].Type: expected 'ORGANIZATION', got 'OTHER' (sole divergence of the step; Text/offsets/Score and all other entities match)

Cause 4 - comprehend-detect-suite-single-document#task#7, DetectTargetedSentiment (mentions misanchored from entity index 2 on):
  $.Entities[2].Mentions[0].BeginOffset: expected 196, got 150
  $.Entities[2].Mentions[0].EndOffset: expected 218, got 162
  $.Entities[2].Mentions[0].Text: expected 'john.smith@example.com', got 'Example Corp'
  $.Entities[2].Mentions[0].Type: expected 'OTHER', got 'ORGANIZATION'
  $.Entities[2].Mentions[0].GroupScore: expected 0.9999629855155944, got 1.0
  $.Entities[3].Mentions[0].BeginOffset/EndOffset/Text/Type and $.Entities[4].Mentions[0].BeginOffset/EndOffset/Text/Type diverge the same way; mention Score and MentionSentiment.SentimentScore members (Negative/Neutral/Positive) diverge for entities 0-4, e.g. $.Entities[0].Mentions[0].MentionSentiment.SentimentScore.Positive expected 9.999999974752427e-07, got 0.3097713887691498

Cause 5 - comprehend-batch-key-phrases-whole-call-refusals#task#1, BatchDetectKeyPhrases:
  $.ResultList[1].KeyPhrases[0].EndOffset: expected 4949, got 5000 (span clamped to the document end instead of the phrase boundary)
  $.ResultList[1].KeyPhrases[0].Text: diverges accordingly - the emulator returns a longer repeated-noun string than the recorded phrase
  $.ResultList[1].KeyPhrases[1]: diverges in presence/content, so the document is segmented into a different set of phrases
  $.ResultList[1].KeyPhrases[0].Score: expected 0.8039007782936096, got 0.9999997615814209; $.ResultList[0].KeyPhrases[0].Score expected 0.9999857544898988, got 0.9999285936355591; $.ResultList[0].KeyPhrases[1].Score expected 0.9999053478240968, got 0.9997500777244568

## Steps to Reproduce
1. Clone the repo, boot the emulator from the checkout and replay the wire corpus (replay_wire_corpus). Fixtures comprehend-batch-detect-syntax-batch-size-limit-rejected, comprehend-batch-syntax-whole-call-refusals, comprehend-detect-entities-document-bytes-refusals, comprehend-detect-suite-single-document and comprehend-batch-key-phrases-whole-call-refusals all replay with no blocked or errored step; replay reports stub_path empty and owned_by EMPTY for every step below.
2. Cause 1: comprehend-batch-detect-syntax-batch-size-limit-rejected step task#1 - BatchDetectSyntax over the fixture's 25-document TextList. Read $.ResultList[*].SyntaxTokens[1].PartOfSpeech.Tag: every document returns 'NOUN' where the recording has 'VERB', while token text and offsets match.
3. Cause 2: comprehend-batch-syntax-whole-call-refusals step task#1 - BatchDetectSyntax over the long document. Read $.ResultList[1].SyntaxTokens[*].PartOfSpeech: tokens recorded PROPN come back NOUN and tokens recorded NOUN come back PROPN, and every diverging token's Score is the literal 1.0 even where the recording is in the 0.54-0.73 range.
4. Cause 3: comprehend-detect-entities-document-bytes-refusals step task#1 - DetectEntities. $.Entities[1].Type is 'OTHER' where the recording has 'ORGANIZATION'; confirm its Text and offsets match so only the classifier is at fault.
5. Cause 4: comprehend-detect-suite-single-document step task#7 - DetectTargetedSentiment. Slice the submitted document at $.Entities[2..4].Mentions[0].BeginOffset/EndOffset: the returned spans do not contain the recorded mention text, Text and Type belong to a different span, and GroupScore is the literal 1.0.
6. Cause 5: comprehend-batch-key-phrases-whole-call-refusals step task#1 - BatchDetectKeyPhrases. Read $.ResultList[1].KeyPhrases: the first phrase's EndOffset equals the document length (5000) instead of the recorded phrase boundary (4949), its Text is correspondingly longer, and the phrase count for the document differs.
7. Re-replay ALL FIVE fixtures after the fix: comprehend-batch-detect-syntax-batch-size-limit-rejected#task#1, comprehend-batch-syntax-whole-call-refusals#task#1, comprehend-detect-entities-document-bytes-refusals#task#1, comprehend-detect-suite-single-document#task#7 and comprehend-batch-key-phrases-whole-call-refusals#task#1 must all match, not only the representative.
