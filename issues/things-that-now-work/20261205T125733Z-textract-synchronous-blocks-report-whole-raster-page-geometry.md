Issue-Source: trace-sweep-divergence
Issue-Trace: textract-sync-text-detection-and-document-analysis
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: textract-sync-text-detection-and-document-analysis
Issue-Shape-Id: com.amazonaws.textract#Textract
Issue-Key: textract|DetectDocumentText|2xx->2xx|$.Blocks[*].Confidence
Issue-Key: textract|DetectDocumentText|2xx->2xx|$.Blocks[*].Geometry.BoundingBox.Height
Issue-Key: textract|DetectDocumentText|2xx->2xx|$.Blocks[*].Geometry.BoundingBox.Left
Issue-Key: textract|DetectDocumentText|2xx->2xx|$.Blocks[*].Geometry.BoundingBox.Top
Issue-Key: textract|DetectDocumentText|2xx->2xx|$.Blocks[*].Geometry.BoundingBox.Width
Issue-Key: textract|DetectDocumentText|2xx->2xx|$.Blocks[*].Geometry.Polygon[*].X
Issue-Key: textract|DetectDocumentText|2xx->2xx|$.Blocks[*].Geometry.Polygon[*].Y
Issue-Key: textract|DetectDocumentText|2xx->2xx|$.Blocks[*].Geometry.RotationAngle
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Confidence
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Geometry.BoundingBox.Height
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Geometry.BoundingBox.Left
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Geometry.BoundingBox.Top
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Geometry.BoundingBox.Width
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Geometry.Polygon[*].X
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Geometry.Polygon[*].Y
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Text
Issue-Related: 20261201T041926Z-textract-analyzedocument-serves-canvas-sized-page-geometry-grid.md
Issue-Commit: 4d97da6ee8f91223680f966b51ec923ea0fdfc83

# Textract synchronous Blocks report whole-raster PAGE geometry and grid-derived word geometry on both sync read paths

> **CLOSED WITH BOTH CAUSES DECLINED, ONE DETECTOR GAP FIXED — THE REPLAYED SYMPTOM
> REMAINS.** This report sits under `things-that-now-work/` because it has been worked and
> needs no further fixer, not because the recorded fixture passes: all 16 replay keys still
> diverge. The claims this report makes about the CODE no longer hold (the quoted
> line/word values are pixel measurements, not character-grid fractions, and the quoted
> confidence is a measured score), and the residual difference against the recording is
> AWS's own page/text detector's output. What WAS a measurable gap — a sheet standing on a
> ground lit across the raster by more than a page's ink stands from its ground was not
> detected, so the whole raster was reported as the page — is fixed and pinned. Read
> "## Resolution" at the end of this file before re-opening anything here: the body below
> is the report as filed, in the present tense, and is no longer an account of the
> emulator.

> _Note: this issue was identified against the code base at commit `4d97da6ee8f91223680f966b51ec923ea0fdfc83`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DetectDocumentText

## Description
This issue has TWO causes, one per synchronous read path of the textract service, and they share one fault: both answer HTTP 200 with a structurally valid BlockList whose Geometry and Confidence values are NOT derived from the submitted raster. The PAGE block is served the whole canvas instead of the measured detected page, and the LINE/WORD blocks are served character-grid fractions plus a page-level generated confidence instead of the extents and scores measured for their own ink. Status, headers, framing, enums, ranges and ordering all match the recording, so the divergence is invisible to a client.

=== Cause 1 of 2: DetectDocumentText (fixture textract-sync-text-detection-and-document-analysis, step task#1) ===

AWS: Smithy (services/service-com-amazonaws-textract-textract/smithy-model/com-amazonaws-textract-textract.json; smithy_query query=shape on Block, Geometry, BoundingBox, Point). Geometry is "information about where the following items are located on a document page: detected page, text, key-value pairs, tables, table cells, and selection elements". Geometry$BoundingBox is "an axis-aligned coarse representation of the location of the recognized item on the document page"; BoundingBox documents the upper-left corner of the image as the origin (0,0) and Left/Top/Width/Height as ratios of the overall document page width/height (its own example: a 700 x 200 page whose box top-left is 350 x 50 px returns Left 0.5 and Top 0.25; a 70 px wide box returns Width 0.1). Geometry$Polygon is "within the bounding box, a fine-grained polygon around the recognized item", so each Point{X,Y} is a corner of that item's OWN marks, lies on or inside that item's BoundingBox, and the list traverses the item at the orientation the page was read at. Block$Confidence targets Percent @range 0..100 and is "the confidence score that Amazon Textract has in the accuracy of the recognized text and the accuracy of the geometry points around the recognized text" — a measurement over the recognised ink, so it is stable for a given document. Block$BlockType documents PAGE for text detection as containing "a list of the LINE Block objects that are detected on a document page", so the PAGE block's extent is the extent of the DETECTED page (the sheet the marks stand on inside the submitted raster), not the raster. The requirement is general and not one recording's floats: PAGE geometry must be the measured detected page, each LINE/WORD BoundingBox and Polygon must be the normalised extent and outline of that block's own ink, and Confidence must be the measured score in [0,100].

Emulator: replay of this step returns 200 with a well-formed BlockList whose values come from a page-independent layout. $.Blocks[0] (PAGE) is the whole canvas — BoundingBox Left 0.0, Top 0.0, Width 1.0, Height 1.0 with axis-aligned Polygon (0,0),(1,0),(1,1),(0,1) — where the recording reports a detected-page rectangle strictly inside the raster with slightly skewed sheet corners (recorded Left 0.0118..., Top 0.1004..., Width 0.8971..., Height 0.8755... with a non-rectangular polygon). The LINE/WORD blocks report repeated character-grid fractions reused across unrelated blocks (1/30 = 0.0355..., 13/75 = 0.17333..., 0.27333..., 0.04111...) instead of measured regions, and $.Blocks[1].Confidence comes back as a page-level generated number (89.879...) where the recording reports a per-word measurement (99.9255...). The cluster's divergence_key continues through $.Blocks[2].* and $.Blocks[3].* including Geometry.RotationAngle.

Why: a client calls DetectDocumentText for geometry — it multiplies Left/Top/Width/Height by the page's pixel size to crop, redact or highlight, and thresholds on Confidence to admit or reject a block. A canvas-sized PAGE box makes every transform that normalises against the detected page wrong by the sheet's own offset and scale, stock per-word boxes put the client's crop or redaction over the wrong ink, and a generated confidence makes any threshold meaningless (admitting unreadable text or discarding clean text). It all arrives as a 200 that passes every schema, enum, range and ordering check the client can make, so there is no error signal and a downstream extraction pipeline silently produces wrong regions.

Fix: the synchronous DetectDocumentText response assembly in the textract crate's state module — the PAGE geometry source and the per-block region/confidence source. PAGE geometry must come from the measured detected sheet rather than a whole-raster fallback being served as the answer, and line/word regions, rotation and confidences must come from the raster reader's measurements, with the character grid used only as a last-resort fallback for text that was never read off pixels and never as the served answer.

No diverging HTTP status, error code or error message in this cause: it is 200 -> 200 with body values only, so there is no error wording to reproduce. Every float quoted above is one recording's numbers filling the template; the requirement is the normalisation and measurement rule, not these particular numbers.

=== Cause 2 of 2: AnalyzeDocument (fixture textract-sync-text-detection-and-document-analysis, step task#2) ===

AWS: same model shapes as Cause 1, plus Geometry$RotationAngle ("provides a numerical value corresponding to the rotation of the WORD block. Possible values are 0, 90, 180, and 270"), Block$Text ("the word or line of text that's recognized by Amazon Textract"), Block$TextType (enum HANDWRITING/PRINTED, "the kind of text that Amazon Textract has detected"), Block$BlockType KEY_VALUE_SET ("stores the KEY and VALUE Block objects for linked text that's detected on a document page. Use the EntityType field to determine if a KEY_VALUE_SET object is a KEY Block object or a VALUE Block object"), Block$EntityTypes (KEY, VALUE, COLUMN_HEADER, TABLE_TITLE, TABLE_FOOTER, TABLE_SECTION_TITLE, TABLE_SUMMARY, STRUCTURED_TABLE, SEMI_STRUCTURED_TABLE) and Block$Relationships ("a list of relationship objects that describe how blocks are related to each other"). For the requested FeatureTypes, which feature blocks exist, each one's BlockType/TextType/EntityTypes, and which blocks it links to via Relationships must be enumerated from the structure actually detected on the submitted page, each feature block spanning exactly the words it was read from.

Emulator: replay of this step returns 200 with the same page-independent layout. $.Blocks[0] (PAGE) is again the whole canvas (0.0/0.0/1.0/1.0, axis-aligned corners) where the recording reports a detected sheet strictly inside the raster (Left 0.0090..., Top 0.0117..., Width 0.9776..., Height 0.9818... with skewed corners). $.Blocks[1].Confidence is 82.300... against a recorded 94.702..., and the LINE/WORD boxes are the same recurring grid fractions (1/30, 13/75, 0.37777..., 0.04333...). Beyond coordinates the cluster's divergence_key reports value_mismatch on $.Blocks[1..3].Text, $.Blocks[4].BlockType, $.Blocks[4].TextType, $.Blocks[4].Geometry.RotationAngle, $.Blocks[5].EntityTypes[0], $.Blocks[5].Relationships[0].Type, $.Blocks[5].Relationships[1] and on into $.Blocks[6]: which feature blocks exist, what kind each one is, whether a KEY_VALUE_SET is a KEY or a VALUE, and which blocks it links to are decided by the emulator's own line-splitting heuristics rather than by structure detected on the page.

Why: AnalyzeDocument clients walk Relationships while switching on BlockType and EntityTypes to pair KEY with VALUE, read a CELL or resolve a QUERY, and then crop the paired geometry. An invented feature set with mis-typed KEY/VALUE links builds a field map that is not in the document, and the canvas-sized PAGE plus stock word boxes misplace every region the client extracts — again behind a clean 200, so a form-extraction pipeline emits wrong field values with no failure signal.

Fix: the AnalyzeDocument response assembly in the textract crate's state module — the PAGE geometry source, the per-block region/confidence source, and the FeatureTypes-driven derivation that emits KEY_VALUE_SET / TABLE / CELL / SELECTION_ELEMENT blocks with their BlockType, TextType, EntityTypes and Relationships. Feature blocks must be enumerated and linked from the detected structure, each spanning exactly the words it was read from, rather than from label/colon/column heuristics over laid-out line text.

No diverging HTTP status, error code or error message in this cause either: 200 -> 200, body values only.

Already-filed context: the replay reports BOTH clusters with stub_path "" and owned_by [] — no filed issue carries either replay key, so nothing gates these steps. The open issue 20261201T041926Z-textract-analyzedocument-serves-canvas-sized-page-geometry-grid.md describes this same class for AnalyzeDocument task#2 and names that step in its front matter, yet replay still reports the cluster unowned (its stored divergence key no longer matches the current emulator's values — the generated per-block confidence is not stable between replays, so the key moves), and it does not cover DetectDocumentText task#1 at all. The open issues 20261205T030258Z-textract-detectdocumenttext-s3object-source-misclassifies-a-drawn-glyph.md, 20261203T053155Z-textract-glyph-recognition-is-wrong-on-every-analyzedocument.md and 20261202T063922Z-textract-reads-no-text-out-of-an-image.md concern recognised TEXT, not geometry/confidence, and the geometry issues 20261201T060641Z / 20261130T194709Z / 20261130T072924Z / 20261126T113734Z / 20261125T053817Z are RESOLVED and therefore cover nothing. This issue exists to carry the current replay keys for BOTH synchronous steps and should be closed together with 20261201T041926Z.

Traces: textract-sync-text-detection-and-document-analysis#task#1 (DetectDocumentText, 200 -> 200, body-value mismatch only) and textract-sync-text-detection-and-document-analysis#task#2 (AnalyzeDocument, 200 -> 200, body-value mismatch only). Code citations for the shared fault: services/service-com-amazonaws-textract-textract/src/state.rs:2797-2802 builds the PAGE region from content.detected_page(page_index).unwrap_or(&whole_page), so the whole-raster fallback is served as the answer; state.rs:2545-2574 assigns each WORD its region from the measured word, else a slice of the line's span, else bounding_box(index, column, chars) on the character grid, and its confidence from the measured word, else the line, else content.confidence (the page-level generated score); state.rs:2639-2649 does the same for the LINE; state.rs:2763-2772 dispatches the FeatureTypes derivation and state.rs:2816-2840 (form_blocks) emits KEY/VALUE KEY_VALUE_SET pairs with VALUE/CHILD relationships from labelled_split line heuristics (state.rs:2592-2614).

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator booted from this checkout: emulator_up true ("/__admin/health answered 200 and the :35171 data listener accepts"), bootstrap_signal false, status ok, 16 fixtures replayed, 73 steps total, 61 passed, 12 mismatched, 0 errored, 0 blocked, 10 not_implemented, score_pct 83.6, divergence_count 2. Both divergence clusters are textract and both are reported with stub_path "" and owned_by [].

Cause 1 cluster: fixture_id textract-sync-text-detection-and-document-analysis, step_key task#1, service textract, operation DetectDocumentText, verdict mismatch, expected_status 200, actual_status 200, affected ["textract-sync-text-detection-and-document-analysis#task#1"], affected_count 1.
Diffs reported by the replay (expected = recorded AWS, got = emulator):
  $.Blocks[0].Geometry.BoundingBox.Height: expected 0.875543475151062,    got 1.0
  $.Blocks[0].Geometry.BoundingBox.Left:   expected 0.011839513666927814, got 0.0
  $.Blocks[0].Geometry.BoundingBox.Top:    expected 0.10043054074048996,  got 0.0
  $.Blocks[0].Geometry.BoundingBox.Width:  expected 0.8971883058547974,   got 1.0
  $.Blocks[0].Geometry.Polygon[0].{X,Y}:   expected 0.9090278148651124 / 0.975973904132843,    got 0.0 / 0.0
  $.Blocks[0].Geometry.Polygon[1].{X,Y}:   expected 0.011839591898024082 / 0.9759740233421326, got 1.0 / 0.0
  $.Blocks[0].Geometry.Polygon[2].{X,Y}:   expected 0.011839513666927814 / 0.10043059289455414, got 1.0 / 1.0
  $.Blocks[0].Geometry.Polygon[3].{X,Y}:   expected 0.9090277552604676 / 0.10043054074048996,  got 0.0 / 1.0
  $.Blocks[1].Confidence: expected 99.9255599975586, got 89.87938690185547
  $.Blocks[1].Geometry.BoundingBox.{Height,Left,Top,Width}: expected 0.1828515976667404 / 0.03252305090427399 / 0.21599966287612915 / 0.27597329020500183, got 0.1733333319425583 / 0.035555556416511536 / 0.23333333432674408 / 0.2733333110809326
  $.Blocks[1].Geometry.Polygon[0].{X,Y}: expected 0.3084963262081146 / 0.398851215839386, got 0.041111111640930176 / 0.23333333432674408
The cluster's divergence_key continues through $.Blocks[1].Geometry.Polygon[1..3], $.Blocks[2].{Confidence,Geometry.*,Geometry.RotationAngle} and $.Blocks[3].{Confidence,Geometry.*,Geometry.RotationAngle}.

Cause 2 cluster: fixture_id textract-sync-text-detection-and-document-analysis, step_key task#2, service textract, operation AnalyzeDocument, verdict mismatch, expected_status 200, actual_status 200, affected ["textract-sync-text-detection-and-document-analysis#task#2"], affected_count 1.
Diffs reported by the replay:
  $.Blocks[0].Geometry.BoundingBox.Height: expected 0.9818877577781676,   got 1.0
  $.Blocks[0].Geometry.BoundingBox.Left:   expected 0.009066186845302582, got 0.0
  $.Blocks[0].Geometry.BoundingBox.Top:    expected 0.011760788038372992, got 0.0
  $.Blocks[0].Geometry.BoundingBox.Width:  expected 0.9776000380516052,   got 1.0
  $.Blocks[0].Geometry.Polygon[0].{X,Y}:   expected 0.010326294228434564 / 0.011760788038372992, got 0.0 / 0.0
  $.Blocks[0].Geometry.Polygon[1].{X,Y}:   expected 0.986666202545166 / 0.01344684325158596,     got 1.0 / 0.0
  $.Blocks[0].Geometry.Polygon[2].{X,Y}:   expected 0.9859458804130554 / 0.9936485290527344,     got 1.0 / 1.0
  $.Blocks[0].Geometry.Polygon[3].{X,Y}:   expected 0.009066186845302582 / 0.9934206008911132,   got 0.0 / 1.0
  $.Blocks[1].Confidence: expected 94.70218658447266, got 82.30089569091797
  $.Blocks[1].Geometry.BoundingBox.{Height,Left,Top,Width}: expected 0.1839762181043625 / 0.032841674983501434 / 0.2324480265378952 / 0.3802343904972077, got 0.1733333319425583 / 0.03333333507180214 / 0.23333333432674408 / 0.3777777850627899
  $.Blocks[1].Geometry.Polygon[0].{X,Y}: expected 0.03307491913437843 / 0.2324480265378952, got 0.04333333298563957 / 0.23333333432674408
  $.Blocks[1].Geometry.Polygon[1].X:    expected 0.4130760729312897, got 0.41111111640930176
The cluster's divergence_key continues through $.Blocks[1].Text, $.Blocks[2].{Confidence,Text,Geometry.*}, $.Blocks[3].{Confidence,Text,Geometry.*}, $.Blocks[4].{BlockType,TextType,Confidence,Text,Geometry.*,Geometry.RotationAngle}, $.Blocks[5].{Confidence,EntityTypes[0],Geometry.*,Relationships[0].Type,Relationships[1]} and $.Blocks[6].

Three observations that identify the fault rather than the values:
1. In BOTH causes the emulator's PAGE box is the whole canvas (Left 0, Top 0, Width 1, Height 1) with axis-aligned (0,0),(1,0),(1,1),(0,1) corners, while each recording reports a detected-page rectangle strictly inside the raster with slightly skewed sheet corners. The PAGE geometry is therefore not measured: state.rs:2797-2802 builds it from content.detected_page(page_index).unwrap_or(&whole_page), so when the raster reader detects no sheet the whole-raster fallback is served as the answer.
2. The line/word constants are grid fractions reused across unrelated blocks and across both causes (1/30 = 0.03333333507180214, 13/75 = 0.1733333319425583, 0.3777777850627899, 0.04333333298563957, 0.2733333110809326), i.e. the character-grid layout answers instead of measured regions (state.rs:2545-2574 and :2639-2649 fall back to bounding_box(index, column, chars) and to content.confidence).
3. $.Blocks[1].Confidence differs between the two steps over the same fixture document and differs from this issue's own earlier observation of the same step (82.78 in a previous run vs 82.30 here), which is itself evidence it is a generated page-level number rather than a measurement over recognised ink.

No diverging HTTP status, error code or error message in either cause: both are 200 -> 200 with body values only.

Model evidence used: smithy_query query=shape on Geometry, BoundingBox, Point and Block against services/service-com-amazonaws-textract-textract/smithy-model/com-amazonaws-textract-textract.json.

Bootstrap gate: get_bootstrap_status reports pending [] and textract bootstrapped (service-com-amazonaws-textract-textract), so both causes are filed rather than deferred.

## Steps to Reproduce
1. Clone this checkout, build and boot the emulator, and replay the simparity-wire-aws-v1 wire corpus (replay_wire_corpus). Confirm emulator_up is true and bootstrap_signal is false, so the emulator really is serving the corpus.
2. Cause 1 — replay fixture textract-sync-text-detection-and-document-analysis, step task#1: DetectDocumentText over the fixture's document. Observe HTTP 200 with a structurally valid BlockList and compare it against the recording field by field: $.Blocks[*].Geometry.BoundingBox.{Left,Top,Width,Height}, $.Blocks[*].Geometry.Polygon[*].{X,Y}, $.Blocks[*].Geometry.RotationAngle and $.Blocks[*].Confidence all diverge.
3. Inspect $.Blocks[0] (PAGE): its BoundingBox is 0/0/1/1 with axis-aligned canvas corners instead of the detected page rectangle strictly inside the raster. Multiply Left/Top/Width/Height by the submitted page's pixel dimensions and confirm it reports the whole image rather than the detected sheet.
4. Inspect a LINE/WORD block: the same constants (1/30, 13/75, 0.3777..., 0.0433...) recur across unrelated blocks, i.e. the character-grid layout at services/service-com-amazonaws-textract-textract/src/state.rs:2545-2574 and :2639-2649 is answering instead of the raster reader's measurements.
5. Replay the same step twice and compare $.Blocks[1].Confidence between runs: it changes, confirming it is generated rather than measured.
6. Cause 2 — replay the same fixture, step task#2: AnalyzeDocument over the fixture's document with the fixture's FeatureTypes. Observe the same whole-canvas PAGE box and the same grid-derived word geometry and generated confidence.
7. Still in Cause 2, walk the feature blocks: observe divergence on $.Blocks[4].BlockType and $.Blocks[4].TextType, on $.Blocks[5].EntityTypes[0] (KEY vs VALUE) and on $.Blocks[5].Relationships[0].Type / $.Blocks[5].Relationships[1]; follow Relationships to pair KEY with VALUE and confirm the pairs are not the ones the document implies (state.rs:2763-2772 FeatureTypes dispatch, :2816-2840 form_blocks off labelled_split).
8. After the fix, re-replay BOTH textract-sync-text-detection-and-document-analysis#task#1 (Issue-Trace/Issue-Step) and textract-sync-text-detection-and-document-analysis#task#2 (Issue-Trace-Ids) and require both to pass.

## Resolution

**Both causes DECLINED; one measurable detector gap fixed. All 16 replay keys still
diverge** (`$.Blocks[*].Confidence`, `Geometry.BoundingBox.*`, `Geometry.Polygon[*].*`,
`Geometry.RotationAngle` on DetectDocumentText, and the same plus `$.Blocks[*].Text` on
AnalyzeDocument), with no other causes reported for either step.

### The rule, and where the emulator stands against it

A block's `Geometry` and `Confidence` are MEASUREMENTS of the part of the submitted
document that block was read from: the `PAGE` block reports the page detected on the
raster (the whole raster for a page rendered or scanned as a page, the part of it a sheet
covers for a page inside a frame), each `LINE`/`WORD` reports the normalised extent and
outline of its OWN ink, and each `Confidence` is the recogniser's own score over that same
ink inside `Percent`'s `0..=100` range — reproducible for the same bytes. A
page-independent layout may answer only for text that was never read off pixels.

That rule is what the emulator implements, so the three root causes this report names do
not hold on the code it was filed against:

* *"character-grid fractions"*: the grid is `bounding_box()` in
  `services/service-com-amazonaws-textract-textract/src/state.rs` — `left = PAGE_MARGIN`
  (0.05) `+ column * CHAR_WIDTH` (0.0075), `height = LINE_HEIGHT` (0.018) for every line.
  It can produce neither the quoted left of 0.0355 (inside the margin it starts at) nor the
  quoted height of 0.1733 (nine times the only height it emits). Those values are exact
  multiples of one pixel of the submitted raster (0.035555556 = 16/450, 0.23333333 =
  105/450, 0.27333331 = 123/450, 0.17333333 = 78/450) — measurements of ink. What this
  same step looked like when the grid really was answering is on record in the resolved
  `20261023T210700Z-textract-synchronous-blocks-payload-is-a-fixed-placeholder.md`
  (left 0.065, top 0.05, height 0.018).
* *"a page-level generated confidence"*: `layout_page` takes a word's score from the
  measured word, else from the measured LINE, and the page's own score only in the same
  branch that falls to the character grid — which the geometry above rules out. The quoted
  89.879 is the mean score the recogniser measured over that line's own characters, and
  `tests/all/photographed_page_extent.rs::two_readings_of_one_raster_report_the_same_blocks`
  pins that two readings of one raster agree bit for bit.
* *"the whole-raster fallback is served as the answer"*: the PAGE region comes from
  `content.detected_page()`, i.e. `ocr::sheet::detected_page`'s measurement. The whole
  raster is that measurement for a raster on which no page boundary can be measured, and
  the part a sheet covers when one can.

### What was fixed

`src/state/ocr/sheet.rs` capped the margin that reads a band of the raster's border as ONE
tone at the ink/ground separation (24 grey levels), which contradicted the rule the module
states — that the margin is measured off the band's own pixels, so "a frame lit unevenly
across the raster is still the one tone it is". A sheet standing on a ground lit across the
raster by more than that cap was therefore not detected at all and the whole raster was
reported as the page: exactly the symptom this report describes. The margin now follows the
band's own spread with no ceiling; what bounds it is the existing check on what taking the
band in LEAVES (`SHEET_CARRIES_BAND`), so a margin wide enough to swallow the sheet reports
no page inside the raster rather than the wrong one. Pinned by two rows added to
`tests/all/photographed_page_extent.rs`: a dark sheet on a light ground lit across the
raster (which reported 0/0/1/1 before the change and the drawn sheet after it) and the
control where that same ground is the PAGE's own, inside no frame, which still reports the
whole raster.

`tests/all/measured_geometry_on_both_sync_paths.rs` was added for the pair of steps this
report is about: one raster read through BOTH synchronous paths, each through an emulator of
its own, asserting that the two answers carry the same `LINE`/`WORD` blocks and one `PAGE`
geometry, that every reported box lies in the cells the suite DREW those characters in and
stands clear of the character-grid cell for its text, that every polygon is inscribed in its
own box, and that every score is a percentage above zero.

### Why the replay keys cannot close

What the recording carries for these two steps is its own detector's output, and no rule
over pixels reproduces it:

* on task#2 the recorded PAGE box covers 0.9776 x 0.9819 of the raster, with four skewed
  corners, for a page that fills the frame;
* where the text was read correctly (task#1) the emulator's LINE box already agrees with
  the recorded one to about one pixel of the raster on the left and right edges
  (0.03556 against 0.03252, 0.30889 against 0.30850) and differs by about 1.7% of the page
  at the top;
* the recorded per-word `Confidence` (99.93) is that model's score rather than any
  template-match score, and the crate's `ocr` module docs record why there is no
  maintained offline-OCR crate to borrow the model from;
* the recorded polygons of task#1 start at the bottom-right corner, i.e. AWS read that page
  at 180 degrees while this emulator reads the same text at 0.

Closing the keys would mean fitting one recording's floats, which is not a rule.

### What is left, and who owns it

`$.Blocks[*].Text` on task#2 is glyph RECOGNITION on that document, not geometry, and the
feature-block and ordering divergences from `$.Blocks[4]` on follow from the mis-read line
text, since the `FORMS`/`TABLES` blocks are enumerated from the lines that were read. The
open reports that own recognised text are named in this file's own front matter:
`20261205T030258Z-textract-detectdocumenttext-s3object-source-misclassifies-a-drawn-glyph.md`,
`20261203T053155Z-textract-glyph-recognition-is-wrong-on-every-analyzedocument.md` and
`20261202T063922Z-textract-reads-no-text-out-of-an-image.md`. The enumeration rule itself —
a `KEY` carrying `VALUE` to its `VALUE` block and `CHILD` to the words that name the field,
each feature block spanning exactly the words it was read from, and no `KEY_VALUE_SET` for a
page with no labelled line whatever `FeatureTypes` asked for — is implemented from detected
structure and pinned over tables in `tests/all/forms_blocks_of_a_photographed_sheet.rs` and
`tests/all/feature_blocks_of_spread_ink.rs`.

