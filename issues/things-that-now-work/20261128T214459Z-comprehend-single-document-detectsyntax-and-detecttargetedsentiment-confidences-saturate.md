Issue-Source: trace-sweep-divergence
Issue-Trace: comprehend-detect-suite-single-document
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: comprehend-detect-suite-single-document
Issue-Shape-Id: com.amazonaws.comprehend#Comprehend_20171127
Issue-Key: comprehend|DetectSyntax|2xx->2xx|$.SyntaxTokens[*].PartOfSpeech.Score
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].BeginOffset
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].EndOffset
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].GroupScore
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].MentionSentiment.SentimentScore.Negative
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].MentionSentiment.SentimentScore.Neutral
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].MentionSentiment.SentimentScore.Positive
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].Score
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].Text
Issue-Key: comprehend|DetectTargetedSentiment|2xx->2xx|$.Entities[*].Mentions[*].Type
Issue-Related: 20261127T215650Z-comprehend-token-tags-entity-types-and-key-phrase.md
Issue-Commit: f00d16e8e471e07ac6d35ff544ac03f5d21434a7

# Comprehend single-document DetectSyntax and DetectTargetedSentiment confidences saturate and mention spans are misanchored (2 causes)

> _Note: this issue was identified against the code base at commit `f00d16e8e471e07ac6d35ff544ac03f5d21434a7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DetectSyntax

## Description
TWO net-new root causes in the comprehend crate's SINGLE-DOCUMENT synchronous inference layer, both exercised by fixture comprehend-detect-suite-single-document. Both steps answered HTTP 200 exactly as recorded and every modelled output member is present, so the divergence is entirely in the ANALYSED VALUES and in the per-mention span layout: the emulator saturates per-token confidences onto the constant 1.0 and anchors targeted-sentiment mentions to spans other than the ones they describe, instead of deriving both from the submitted document. A fixer must close BOTH causes (task#6 and task#7) and re-replay BOTH steps, not only the representative.

PRIOR ART (named, NOT covering): 20261126T023639Z-comprehend-single-document-detectsyntax-and-detecttargetedsentiment-mislabel-tokens.md and 20261125T014337Z-comprehend-detectsyntax-detecttargetedsentiment-and-containspiientities-re-segment-the.md are both RESOLVED (listed under fixed), so they cover nothing; the part they did fix is visible in this replay — the DetectSyntax PartOfSpeech.Tag mismatches they describe no longer occur, while the confidence and mention-span divergences below still do. Of the OPEN comprehend issues, 20261127T215650Z-comprehend-inference-confidence-scores-are-drawn-from-a.md owns task#1/#2/#4/#5/#8 of this same fixture (DetectDominantLanguage, DetectEntities, DetectPiiEntities, DetectSentiment, DetectToxicContent), 20261127T063924Z-comprehend-batchdetect-confidence-scores-are-synthesized-per-shape.md and 20261127T215650Z-comprehend-token-tags-entity-types-and-key-phrase.md own BatchDetect* keys on other fixtures, and 20261127T215650Z-comprehend-validation-and-limit-error-messages-diverge-from.md owns the 400-message keys. Replay reports stub_path EMPTY and owned_by EMPTY for the two steps below, i.e. no open issue carries their replay key.

In both causes the recorded floats, tags and offsets are this recording's values for ITS OWN input text and are NOT themselves the requirement. The requirements are the conventions: one confidence per token derived from that token's tagging decision (so it varies per token and is not a single saturated constant), and one mention per real span whose Text is exactly the document substring between its own BeginOffset and EndOffset, whose Type describes that span, and whose MentionSentiment.SentimentScore is a normalised distribution computed for that mention.

Cause 1 of 2: DetectSyntax returns PartOfSpeech.Score saturated to the constant 1.0 for almost every token instead of a confidence derived from that token's tagging decision. Fixture comprehend-detect-suite-single-document, step task#6.
  AWS: Smithy: DetectSyntax(Text required CustomerInputString @length min 1 sensitive, LanguageCode required SyntaxLanguageCode) -> SyntaxTokens: ListOfSyntaxTokens of SyntaxToken{TokenId, Text, BeginOffset, EndOffset, PartOfSpeech: PartOfSpeechTag{Tag: PartOfSpeechTagType enum [ADJ, ADP, ADV, AUX, CONJ, CCONJ, DET, INTJ, NOUN, NUM, O, PART, PRON, PROPN, PUNCT, SCONJ, SYM, VERB], Score — 'The confidence that Amazon Comprehend has that the part of speech was correctly identified'}}. Score is therefore a per-token quantity attached to the tagging decision for THAT token in THAT sentence. Recorded behavior: the confidences vary per token across several decimal places — near-but-below 1.0 on unambiguous tokens (0.9999994039535522, 0.9999939203262328, 0.9999922513961792, 0.9999829530715942, 0.9910897016525269, 0.9870320558547974) and distinctly lower on genuinely ambiguous tokens (0.9503836631774902, 0.9517213702201844) — and no single literal repeats across unrelated tokens.
  Emulator: 16 of the 18 diverging members come back as the single literal 1.0, for tokens the recording scores at 0.9999994039535522, 0.9999939203262328, 0.9999998807907104 (twice), 0.9999991655349731, 0.9999997615814208 (twice), 0.9999922513961792, 0.9910897016525269, 0.9999996423721312, 0.9999945163726808, 0.9999885559082032, 0.9999988079071044, 0.9870320558547974 and 0.9999829530715942. The two ambiguous tokens come back 0.9852216839790344 and 0.9638554453849792 against recorded 0.9503836631774902 and 0.9517213702201844 — i.e. the only tokens that are NOT saturated are still not computed from the token, and the emulator reports them as markedly more certain than AWS does.
  Why: a client that uses DetectSyntax to chunk or filter text thresholds each token on PartOfSpeech.Score ('accept a tag above 0.99, otherwise treat the token as ambiguous and fall back'). With the score pinned at exactly 1.0 no token ever falls below any threshold, so the ambiguity signal AWS provides is destroyed: tokens AWS flags at ~0.95 are presented as certain, and no client can reproduce AWS's accept/review split for the same text.
  Fix: the DetectSyntax handler's tagger/scoring path in the comprehend crate — derive PartOfSpeech.Score from the tagging decision made for each token rather than emitting a saturated constant.
  Traces: comprehend-detect-suite-single-document#task#6.

Cause 2 of 2: DetectTargetedSentiment emits mentions whose Text/Type and Begin/EndOffset belong to a different span than the mention describes, with GroupScore saturated to 1.0 and MentionSentiment.SentimentScore drawn from a floor/ladder table instead of computed per mention. Fixture comprehend-detect-suite-single-document, step task#7.
  AWS: Smithy: DetectTargetedSentiment(Text required CustomerInputString @length min 1 sensitive, LanguageCode required) -> Entities: ListOfTargetedSentimentEntities of TargetedSentimentEntity{DescriptiveMentionIndex, Mentions: ListOfMentions of TargetedSentimentMention{Score 'Model confidence that the entity is relevant. Value range is zero to one, where one is highest confidence', GroupScore 'The confidence that all the entities mentioned in the group relate to the same entity', Text 'The text in the document that identifies the entity' (@length min 1), Type TargetedSentimentEntityType, MentionSentiment: MentionSentiment{Sentiment, SentimentScore{Positive, Negative, Neutral, Mixed} — 'describes the level of confidence that Amazon Comprehend has in the accuracy of its detection of sentiments'}, BeginOffset 'The offset into the document text where the mention begins', EndOffset}}. Every mention is therefore anchored to a real span: Text MUST equal the submitted document's substring between that mention's own BeginOffset and EndOffset, Type MUST be the entity type of that span, and the four SentimentScore members MUST form one normalised distribution over that mention. Recorded behavior: residual sentiment members take small but mutually distinct magnitudes, including exact 0.0 where the model is certain, and each mention carries its own Score and GroupScore.
  Emulator: the mention layout is shifted off its spans and the confidences come from a shared table. $.Entities[2].Mentions[0].BeginOffset/EndOffset come back 150/162 where the recording has 196/218, with Text and Type diverging with them, and the same shift continues into $.Entities[3].Mentions[0] and $.Entities[4].Mentions[0] (BeginOffset, EndOffset, Text, Type all in the cluster's key list) — so the mention reported for one entity group describes another group's span. $.Entities[2].Mentions[0].GroupScore is saturated to 1.0 against recorded 0.9999629855155944. On the value side the per-mention distributions are not computed: $.Entities[0].Mentions[0].MentionSentiment.SentimentScore.Neutral comes back 0.6901879906654358 against recorded 0.9999979734420776 and Positive 0.3097713887691498 against recorded 9.999999974752427e-07 — a decisive NEUTRAL mention turned into a 0.69/0.31 toss-up — and Negative/Mixed arrive as small floor literals (4.0612103475723416e-05 / 4.868698333382326e-09, 2.499999936844688e-05 / 6.249999962015806e-10, 2.9999999242136255e-05 / 9.000000189551827e-10) where the recording has exactly 0.0 for Mixed and Negative. Mention Scores likewise diverge: 0.9573982954025269 against recorded 0.9986129999160768 and 0.7968255281448364 against recorded 0.9999549984931946.
  Why: a targeted-sentiment client slices the document with BeginOffset/EndOffset to highlight each mention and keys its per-aspect verdict on Type and on that mention's SentimentScore. When the offsets, Text and Type name a different span than AWS reports, the client attributes sentiment to the wrong part of the text and mistypes the entity, so the aspect-level report is about entities the document does not place there. The saturated GroupScore removes the coreference-confidence signal entirely, and reporting 0.69/0.31 where AWS reports ~1.0/~1e-06 flips a clear-cut mention into an ambiguous one, changing which mentions a confidence-gated pipeline keeps.
  Fix: the DetectTargetedSentiment handler in the comprehend crate — anchor every TargetedSentimentMention to the span it actually matched in the submitted Text (Text == document[BeginOffset..EndOffset], Type from that span), and compute Score, GroupScore and a normalised per-mention MentionSentiment.SentimentScore from that mention instead of selecting from a shared floor/ladder table.
  Traces: comprehend-detect-suite-single-document#task#7.

## Evidence
Both steps: expected HTTP 200, got HTTP 200; response shape and all modelled members present; replay verdict 'mismatch', stub_path EMPTY, owned_by EMPTY for each. Trace set simparity-wire-aws-v1, fixture comprehend-detect-suite-single-document. The divergence is confined to body values and per-mention span data.

Cause 1 — comprehend-detect-suite-single-document#task#6, DetectSyntax (18 diverging members):
  $.SyntaxTokens[0].PartOfSpeech.Score: expected 0.9999994039535522, got 1.0
  $.SyntaxTokens[1].PartOfSpeech.Score: expected 0.9999939203262328, got 1.0
  $.SyntaxTokens[2].PartOfSpeech.Score: expected 0.9999998807907104, got 1.0
  $.SyntaxTokens[4].PartOfSpeech.Score: expected 0.9999998807907104, got 1.0
  $.SyntaxTokens[5].PartOfSpeech.Score: expected 0.9999991655349731, got 1.0
  $.SyntaxTokens[6].PartOfSpeech.Score: expected 0.9503836631774902, got 0.9852216839790344
  $.SyntaxTokens[10].PartOfSpeech.Score: expected 0.9999997615814208, got 1.0
  $.SyntaxTokens[11].PartOfSpeech.Score: expected 0.9517213702201844, got 0.9638554453849792
  $.SyntaxTokens[12].PartOfSpeech.Score: expected 0.9999922513961792, got 1.0
  $.SyntaxTokens[15].PartOfSpeech.Score: expected 0.9910897016525269, got 1.0
  $.SyntaxTokens[22].PartOfSpeech.Score: expected 0.9999997615814208, got 1.0
  $.SyntaxTokens[24].PartOfSpeech.Score: expected 0.9999996423721312, got 1.0
  $.SyntaxTokens[27].PartOfSpeech.Score: expected 0.9999945163726808, got 1.0
  $.SyntaxTokens[28].PartOfSpeech.Score: expected 0.9999885559082032, got 1.0
  $.SyntaxTokens[29].PartOfSpeech.Score: expected 0.9999998807907104, got 1.0
  $.SyntaxTokens[30].PartOfSpeech.Score: expected 0.9999988079071044, got 1.0
  $.SyntaxTokens[33].PartOfSpeech.Score: expected 0.9870320558547974, got 1.0
  $.SyntaxTokens[34].PartOfSpeech.Score: expected 0.9999829530715942, got 1.0
  16 of 18 emulator values are the identical literal 1.0. No PartOfSpeech.Tag diverges in this replay, which is what distinguishes this from the RESOLVED tag-mislabelling issue.

Cause 2 — comprehend-detect-suite-single-document#task#7, DetectTargetedSentiment (cluster key list names 38 diverging members across $.Entities[0..4].Mentions[0]):
  $.Entities[2].Mentions[0].BeginOffset: expected 196, got 150
  $.Entities[2].Mentions[0].EndOffset: expected 218, got 162
  $.Entities[2].Mentions[0].Text and .Type: diverge (cluster key list) — the mention is reported at another group's span
  $.Entities[3].Mentions[0].BeginOffset / .EndOffset / .Text / .Type: diverge (cluster key list)
  $.Entities[4].Mentions[0].BeginOffset / .EndOffset / .Text / .Type: diverge (cluster key list)
  $.Entities[2].Mentions[0].GroupScore: expected 0.9999629855155944, got 1.0
  $.Entities[0].Mentions[0].MentionSentiment.SentimentScore.Neutral: expected 0.9999979734420776, got 0.6901879906654358
  $.Entities[0].Mentions[0].MentionSentiment.SentimentScore.Positive: expected 9.999999974752427e-07, got 0.3097713887691498
  $.Entities[0].Mentions[0].MentionSentiment.SentimentScore.Negative: expected 9.999999974752427e-07, got 4.0612103475723416e-05
  $.Entities[0].Mentions[0].MentionSentiment.SentimentScore.Mixed: expected 0.0, got 4.868698333382326e-09
  $.Entities[0].Mentions[0].Score: expected 0.9986129999160768, got 0.9573982954025269
  $.Entities[1].Mentions[0].MentionSentiment.SentimentScore.Mixed: expected 0.0, got 6.249999962015806e-10
  $.Entities[1].Mentions[0].MentionSentiment.SentimentScore.Negative: expected 0.0, got 2.499999936844688e-05
  $.Entities[1].Mentions[0].MentionSentiment.SentimentScore.Neutral: expected 0.9999989867210388, got 0.9999499917030334
  $.Entities[1].Mentions[0].MentionSentiment.SentimentScore.Positive: expected 9.999999974752427e-07, got 2.499999936844688e-05
  $.Entities[1].Mentions[0].Score: expected 0.9999549984931946, got 0.7968255281448364
  $.Entities[2].Mentions[0].MentionSentiment.SentimentScore.Mixed: expected 0.0, got 9.000000189551827e-10
  $.Entities[2].Mentions[0].MentionSentiment.SentimentScore.Negative: expected 0.0, got 2.9999999242136255e-05
  $.Entities[2].Mentions[0].MentionSentiment.SentimentScore.Neutral: expected 1.0, got 0.9999399781227112
  $.Entities[2].Mentions[0].MentionSentiment.SentimentScore.Positive: expected 0.0, got ~2.9999999e-05
  The same floor magnitudes (~2.5e-05 / ~3.0e-05 for Negative and Positive, ~1e-09 for Mixed) recur across unrelated mentions where the recording has exact 0.0 — the distributions are table-driven, not per-mention.

## Steps to Reproduce
1. git_clone the repo, boot the emulator from the checkout and replay the wire corpus (replay_wire_corpus) of trace set simparity-wire-aws-v1. Fixture comprehend-detect-suite-single-document replays with no blocked or errored step; replay reports stub_path EMPTY and owned_by EMPTY for steps task#6 and task#7.
2. Cause 1: step task#6 — DetectSyntax with the fixture's Text and LanguageCode. Collect $.SyntaxTokens[*].PartOfSpeech.Score: 16 of the 18 diverging tokens come back as exactly 1.0 (recording: distinct per-token values such as 0.9999994039535522, 0.9910897016525269, 0.9870320558547974), and the two ambiguous tokens come back 0.9852216839790344 / 0.9638554453849792 against recorded 0.9503836631774902 / 0.9517213702201844. Apply any 'score > 0.99' token filter: on the emulator every token passes, on AWS two do not.
3. Cause 2: step task#7 — DetectTargetedSentiment with the same Text and LanguageCode. For each $.Entities[i].Mentions[0], slice the REQUEST's Text with the returned BeginOffset/EndOffset and compare against the returned Text and Type. For Entities[2] the emulator returns offsets 150/162 where AWS recorded 196/218, with Text and Type shifted with them, and the same shift continues through Entities[3] and Entities[4] — the mention does not describe the span it points at.
4. Still in task#7, read $.Entities[*].Mentions[0].MentionSentiment.SentimentScore and .GroupScore: Entities[0] comes back Neutral 0.6901879906654358 / Positive 0.3097713887691498 against recorded 0.9999979734420776 / 9.999999974752427e-07, Mixed and Negative arrive as ~1e-09 / ~2.5e-05 floor magnitudes where the recording has exactly 0.0, and Entities[2].Mentions[0].GroupScore is 1.0 against recorded 0.9999629855155944.
5. After the fix, re-replay BOTH steps of fixture comprehend-detect-suite-single-document — task#6 (the representative, DetectSyntax) AND task#7 (DetectTargetedSentiment) — not only the representative.
