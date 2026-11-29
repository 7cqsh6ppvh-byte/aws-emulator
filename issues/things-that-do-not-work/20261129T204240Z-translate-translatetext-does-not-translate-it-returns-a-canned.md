Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: translate.translate-text-basic-round-trip
Issue-Shape-Id: com.amazonaws.translate#AWSShineFrontendService_20170701
Issue-Key: translate.translate-text-basic-round-trip|run#15|AssertionError|assert word in round_tripped, (
Issue-Commit: 72d0b10cadaa81b0179b0319587af593dc564142

# TranslateText does not translate: it returns a canned "no translation model runs in this emulator" notice instead of target-language text, so an en->es->en round trip loses the source's content words

> _Note: this issue was identified against the code base at commit `72d0b10cadaa81b0179b0319587af593dc564142`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TranslateText

## Description
One net-new cause in Amazon Translate's TranslateText data plane.

Cause 1 of 1: TranslateText produces no translation of the request's text; it answers a fixed English notice sentence that merely reports the request's parameters.

Related open issue: `20261029T192448Z-translate-translatetext-returns-the-source-text-with-a-synthetic.md` does NOT cover this. That issue's Cause 1 is grounded in a DIFFERENT assertion of the same check (`assert source_text not in spanish` — the English source smuggled through behind an `[mt:en->es] ` marker), and that specific behavior no longer occurs: the handler no longer echoes the request text. The check now fails one assertion later, at the round-trip content-word assertion, against a different emulator answer (a canned notice sentence built by `emulated_translation`). The replay key is therefore new and this cause must be closed separately: removing the marker and ceasing to echo the source did not make TranslateText translate.

AWS: Smithy: TranslateText output `TranslatedText` is @required, targets `TranslatedTextString` (@length 0..20000, @pattern `^[\P{M}\p{M}]{0,20000}$`), documented as "The translated text."; the operation is documented as "Translates input text from the source language to the target language." Input `Text` is @required `BoundedLengthString` (@length 1..10000), `SourceLanguageCode`/`TargetLanguageCode` are @required `LanguageCodeString` (@length 2..5). HTTP 200 on success; the modeled refusals are DetectedLanguageLowConfidenceException/InvalidRequestException/TextSizeLimitExceededException/UnsupportedLanguagePairException (400), ResourceNotFoundException (404), TooManyRequestsException (429), InternalServerException (500), ServiceUnavailableException (503). The behavioral requirement for a SUPPORTED pair is therefore: `TranslatedText` is a rendering of the request's `Text` in the language named by `TargetLanguageCode`, so (a) it carries the semantic content of the input rather than facts about the request, and (b) feeding it back with the pair reversed recovers the original's content words. `SourceLanguageCode`/`TargetLanguageCode` echo the resolved pair. No error is returned for a supported pair and in-range text.

Emulator: status 200 and both language codes are correct, but `TranslatedText` is a fixed English notice that describes the request instead of translating it. For `TranslateText(Text='Hello, how are you doing today?', SourceLanguageCode='en', TargetLanguageCode='es')` it answers `No translation model runs in this emulator. The 31 character(s) of en text this request carried were not translated into es.` Feeding that string back as `Text` with `SourceLanguageCode='es', TargetLanguageCode='en'` yields the same template again, now describing the second request: `No translation model runs in this emulator. The 124 character(s) of es text this request carried were not translated into en.` The only parts of the answer that vary with the request are the character count, the source code and the target code; none of the input's words survive, in either leg. The fixed text of the notice ("No translation model runs in this emulator. The ... character(s) of ... text this request carried were not translated into ....") is emulator-invented prose that AWS never emits for a successful TranslateText.

Why: a client that displays, stores, indexes, diffs, or re-translates the result gets prose about the emulator instead of content, while the response claims success (200) with the requested `TargetLanguageCode`. The answer is not even in the declared target language (it is English regardless of `TargetLanguageCode`), so language-detection or validation downstream sees a mismatch. Worse, because the output is content-free, any pipeline that chains two TranslateText calls (translate-then-back, pivot translation, or re-translation of stored output) silently destroys the payload rather than failing visibly: the second leg translates the notice, not the user's text. A caller cannot distinguish "translated" from "not translated" from the response.

Fix: the TranslateText handler's text-production path in the translate service crate — the `emulated_translation(...)` call that builds the answer and the shared helper behind it in the crate's state module. It must emit target-language text derived from `input.text` for the resolved pair (content-preserving in both directions of a reversed pair) rather than a notice sentence assembled from the request's metadata. The surrounding resolution (language support, terminology resolution, size refusals) is unaffected.

Traces: translate.translate-text-basic-round-trip. Handler site in the checkout: services/service-com-amazonaws-translate-awsshinefrontendservice-20170701/src/ops/translate_text.rs lines 289-306 (the `emulated_translation(...)` call) and line 335 (`let translated_text = translation.text;`); the notice template lives in the crate's `state` module behind `emulated_translation`.

## Evidence
Replay of behavioral suite simparity-behavioral-aws-v1 against the emulator (translate 19/23 passed; bootstrap_signal=false, so the emulator was serving and answering).

[mismatch] translate.translate-text-basic-round-trip:
  AssertionError: round trip lost key content word 'how': got 'no translation model runs in this emulator. the 124 character(s) of es text this request carried were not translated into en.' from 'No translation model runs in this emulator. The 31 character(s) of en text this request carried were not translated into es.'

Leg 1 request: TranslateText(Text='Hello, how are you doing today?', SourceLanguageCode='en', TargetLanguageCode='es').
  Expected: HTTP 200 with SourceLanguageCode='en', TargetLanguageCode='es' and TranslatedText a Spanish rendering of the input (not containing the English source).
  Got: HTTP 200 with the correct codes but TranslatedText = 'No translation model runs in this emulator. The 31 character(s) of en text this request carried were not translated into es.'

Leg 2 request: TranslateText(Text=<leg 1's TranslatedText>, SourceLanguageCode='es', TargetLanguageCode='en').
  Expected: TranslatedText recovers the original's content words ('how', 'today').
  Got: 'No translation model runs in this emulator. The 124 character(s) of es text this request carried were not translated into en.' — the same template re-applied to leg 2's request, with none of leg 1's or the original's words.

Fixed text vs variable parts of the emulator's string: the fixed, emulator-invented text is 'No translation model runs in this emulator. The ' / ' character(s) of ' / ' text this request carried were not translated into ' / '.'; the only variable parts are the character count of `Text` (31, 124 above) and the resolved source/target codes (en, es / es, en). The quoted counts and sentences are this run's values filling that template — the requirement is the general behavior (target-language, content-preserving output), not these strings.

Note on scope: the earlier `[mt:en->es] <source text>` behavior filed under 20261029T192448Z-...-synthetic.md is gone — the check's 'source smuggled through' assertion now passes. The failure above is a later assertion against the new answer.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay behavioral suite simparity-behavioral-aws-v1 (run_behavioral_suite) and re-run the check in trace_ids: translate.translate-text-basic-round-trip.
3. Call TranslateText(Text='Hello, how are you doing today?', SourceLanguageCode='en', TargetLanguageCode='es'). Assert status 200, SourceLanguageCode=='en', TargetLanguageCode=='es', TranslatedText non-empty, TranslatedText != Text, and the English source is NOT a substring of TranslatedText.
4. Feed the returned TranslatedText back: TranslateText(Text=<that value>, SourceLanguageCode='es', TargetLanguageCode='en'). Assert the Spanish intermediate is not smuggled through, and assert the lowercased result CONTAINS the original's content words 'how' and 'today'.
5. Observe step 4 fails: the result is the canned notice sentence describing request 2, carrying none of the original words. Any supported pair and any input text reproduces it — the answer never contains the input's words.
