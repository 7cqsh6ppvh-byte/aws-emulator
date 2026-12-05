Issue-Source: trace-sweep-divergence
Issue-Trace: comprehend-detect-suite-single-document
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: comprehend-detect-suite-single-document
Issue-Shape-Id: com.amazonaws.comprehend#Comprehend_20171127
Issue-Key: comprehend|DetectKeyPhrases|2xx->2xx|$.KeyPhrases[*]
Issue-Key: comprehend|DetectKeyPhrases|2xx->2xx|$.KeyPhrases[*].BeginOffset
Issue-Key: comprehend|DetectKeyPhrases|2xx->2xx|$.KeyPhrases[*].EndOffset
Issue-Key: comprehend|DetectKeyPhrases|2xx->2xx|$.KeyPhrases[*].Score
Issue-Key: comprehend|DetectKeyPhrases|2xx->2xx|$.KeyPhrases[*].Text
Issue-Commit: 5288b922c312e04cb7c19f584018d37453d8bfd8

# Comprehend DetectKeyPhrases segments a single document into a different set of key phrases

> _Note: this issue was identified against the code base at commit `5288b922c312e04cb7c19f584018d37453d8bfd8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DetectKeyPhrases

## Description
ONE net-new root cause in the comprehend crate's synchronous single-document DetectKeyPhrases handler: its noun-phrase segmenter draws phrase boundaries that do not agree with AWS's, so the operation answers HTTP 200 (as recorded, with no error code and no error message, and the KeyPhrases envelope well-formed) but returns a DIFFERENT NUMBER of key phrases, with different Text and different BeginOffset/EndOffset from the third phrase onward, and with Score drifting on every phrase.

PRIOR ART (named, NOT covering): 20261201T082840Z-comprehend-annotation-content-ignores-the-submitted-text-part.md is OPEN and its cause 5 is about BatchDetectKeyPhrases clamping a phrase span to the document end in fixture comprehend-batch-key-phrases-whole-call-refusals; 20261201T082840Z-comprehend-inference-confidences-are-synthesized-from-a-shared.md is OPEN and about confidence VALUES; 20261201T185428Z-comprehend-batch-and-targeted-inference-responses-are-synthesized.md is OPEN and about the batch fan-out. Replay reports owned_by EMPTY for this cluster, so none of them owns it. 20261022T171625Z-comprehend-detectkeyphrases-stub.md is OPEN and claims the operation is an unimplemented scaffold stub, but replay shows stub_path EMPTY and a real 200 response for this step, so that issue does not cover this fidelity defect either.

Cause 1 of 1: DetectKeyPhrases over a single document returns a phrase list that is segmented differently from AWS's, which shifts every later phrase's Text and offsets and changes the phrase count. Fixture comprehend-detect-suite-single-document, step task#3.
  AWS: Smithy: DetectKeyPhrases(Text: CustomerInputString required @length min 1 sensitive; LanguageCode: LanguageCode required) -> KeyPhrases: ListOfKeyPhrases; errors InvalidRequestException / TextSizeLimitExceededException / UnsupportedLanguageException (400), InternalServerException (500). KeyPhrase = {Score 'The level of confidence that Amazon Comprehend has in the accuracy of the detection', Text 'The text of a key noun phrase' @length min 1, BeginOffset 'The zero-based offset from the beginning of the source text to the first character in the key phrase', EndOffset 'the last character in the key phrase'}. The requirement: a key phrase is one complete noun phrase of the submitted text; its BeginOffset/EndOffset delimit EXACTLY the characters of the Text reported for it, a coordinated noun phrase is returned as the single phrase the extractor found rather than split at the conjunction, and the list contains one entry per phrase the extractor found, in document order. HTTP 200 with no error code.
  Emulator: the response is 200 but carries TEN KeyPhrases where the recording has EIGHT, and the segmentation differs in both directions: one phrase the recording bounds at a shorter span is returned extended over the following word (recorded Text 'machine' ending at offset 76 comes back as 'machine learning' ending at 85), while a coordinated phrase the recording returns whole is returned split at the conjunction (recorded 'insights and relationships' ending at 120 comes back as 'insights' ending at 102, with 'relationships' emitted as a separate later entry). From index 2 on, every entry's Text, BeginOffset and EndOffset therefore belong to a different phrase than the recording's entry at that index, and two surplus entries ($.KeyPhrases[8], $.KeyPhrases[9]) appear past the end of the recorded list. Score diverges on every phrase as well (e.g. index 1 expected 0.9994580149650574, got 0.9954900145530701).
  Why: clients consume key phrases positionally and by offset - they slice the submitted document at BeginOffset/EndOffset to highlight the phrase, index one document entry per phrase, or take the top-N phrases. A different segmentation means a client built against AWS highlights the wrong characters, indexes phrases that AWS never returns ('relationships' as its own phrase) and misses the ones it does ('insights and relationships'), and any count or top-N derived from the emulator does not transfer to AWS. Nothing in the 200 response signals the difference, so the failure is silent.
  Fix: the DetectKeyPhrases handler's phrase segmenter in the comprehend crate (the single-document synchronous path, not the batch fan-out) - bound each phrase at the noun-phrase boundary the extractor found, keep a coordinated noun phrase whole instead of splitting it at the conjunction, stop extending a phrase over the following token, derive Text from exactly the BeginOffset/EndOffset span of the submitted document, and emit one KeyPhrase per extracted phrase so the list length matches the extraction rather than the segmenter's tokenisation. The per-phrase Score must come from the extractor for that phrase.
  Traces: comprehend-detect-suite-single-document#task#3.

The offsets, phrase strings and scores quoted here are THIS recording's values for ITS OWN input text and are not themselves the requirement; the requirement is the convention above - exact span/Text agreement, whole coordinated noun phrases, and one entry per extracted phrase. HTTP status 200, the absence of any error code or error message, and the KeyPhrases response shape are already correct and must stay correct.

## Evidence
Step comprehend-detect-suite-single-document#task#3, DetectKeyPhrases: expected HTTP 200, got HTTP 200; replay verdict 'mismatch'; no error code and no error message involved; stub_path EMPTY and owned_by EMPTY.

Segmentation (phrase boundaries drawn differently in both directions):
  $.KeyPhrases[2].Text: expected 'machine', got 'machine learning'
  $.KeyPhrases[2].EndOffset: expected 76, got 85
  $.KeyPhrases[3].Text: expected 'insights and relationships', got 'insights'
  $.KeyPhrases[3].EndOffset: expected 120, got 102
  $.KeyPhrases[4].Text: expected 'text', got 'relationships'; BeginOffset expected 124, got 107; EndOffset expected 128, got 120
  $.KeyPhrases[5].Text: expected 'John Smith', got 'text'; BeginOffset expected 130, got 124; EndOffset expected 140, got 128
  $.KeyPhrases[6].Text: expected 'Example Corp', got 'John Smith'; BeginOffset expected 150, got 130; EndOffset expected 162, got 140
  $.KeyPhrases[7].Text: expected 'Seattle', got 'Example Corp'; BeginOffset expected 166, got 150; EndOffset expected 173, got 162
  $.KeyPhrases[8]: extra (expected None, got a phrase {'Text': 'Seattle', 'BeginOffset': 166, ...})
  $.KeyPhrases[9]: extra (expected None, got a further phrase)
Every index from 2 on is off by one phrase, i.e. the whole tail of the list is shifted, and the returned list is two entries longer than the recorded one.

Confidence drift riding along on the same step:
  $.KeyPhrases[0].Score: expected 0.9998900890350342, got 0.9999362230300903
  $.KeyPhrases[1].Score: expected 0.9994580149650574, got 0.9954900145530701
  $.KeyPhrases[2].Score: expected 0.999082088470459, got 0.9806562066078186
  $.KeyPhrases[3..7].Score diverge likewise.

Model evidence: Smithy DetectKeyPhrases input {Text required @length min 1 sensitive, LanguageCode required}; output {KeyPhrases: ListOfKeyPhrases}; KeyPhrase members Score / Text (@length min 1, 'The text of a key noun phrase') / BeginOffset ('zero-based offset ... to the first character in the key phrase') / EndOffset ('... to the last character in the key phrase').

## Steps to Reproduce
1. Clone the repo, boot the emulator from the checkout and replay the wire corpus (replay_wire_corpus). Fixture comprehend-detect-suite-single-document replays with no blocked and no errored step; replay reports stub_path EMPTY and owned_by EMPTY for step task#3.
2. Step comprehend-detect-suite-single-document#task#3 issues DetectKeyPhrases with the fixture's single Text and LanguageCode. The response is HTTP 200, as recorded.
3. Count $.KeyPhrases: the emulator returns 10 entries where the recording has 8 ($.KeyPhrases[8] and $.KeyPhrases[9] are extra).
4. Compare entry by entry from index 2: the emulator merges the recorded phrase 'machine' with the following word ('machine learning', EndOffset 85 instead of 76) and splits the recorded coordinated phrase 'insights and relationships' at the conjunction ('insights', EndOffset 102 instead of 120), after which every later index holds the recording's PREVIOUS phrase - Text, BeginOffset and EndOffset all shifted.
5. Slice the submitted document at each returned BeginOffset/EndOffset and confirm the span matches the entry's own Text (it does), so the defect is the phrase boundaries chosen, not the offset serialisation.
6. Read $.KeyPhrases[*].Score: every phrase's score differs from the recording as well.
7. After the fix, re-replay comprehend-detect-suite-single-document#task#3: the KeyPhrases list must match the recording in length, and in Text/BeginOffset/EndOffset/Score for every entry.
