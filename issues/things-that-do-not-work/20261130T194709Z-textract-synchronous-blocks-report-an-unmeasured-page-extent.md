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
Issue-Related: 20261126T113734Z-textract-analyzedocument-serves-character-grid-geometry-and-templated.md
Issue-Related: 20261130T072924Z-textract-detectdocumenttext-serves-character-grid-geometry-and-a.md
Issue-Commit: 1fe07e04cc7b15cbd432ff8a1c88bd5bdcc61e72

# Textract synchronous Blocks report an unmeasured page extent, character-grid word geometry and templated feature structure

> _Note: this issue was identified against the code base at commit `1fe07e04cc7b15cbd432ff8a1c88bd5bdcc61e72`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DetectDocumentText

## Description
This issue has TWO causes. Both are on the synchronous read path of the textract service, both answer HTTP 200 with a structurally valid BlockList, and the whole divergence is in response-body VALUES — status, headers and framing match the recording exactly, which is what makes it silent to a client. They share one fault: the Block set is assembled from a page-independent layout (a whole-raster PAGE rectangle plus a character grid for lines and words) and, for the analysis path, from a templated feature derivation, instead of from what was measured on the submitted page.

=== Cause 1 of 2: DetectDocumentText (fixture textract-sync-text-detection-and-document-analysis, step task#1) ===

AWS: Smithy (services/service-com-amazonaws-textract-textract/smithy-model/com-amazonaws-textract-textract.json). DetectDocumentText input {Document required}; output {DocumentMetadata, Blocks: BlockList, DetectDocumentTextModelVersion}; modeled errors AccessDeniedException / BadDocumentException / DocumentTooLargeException / InvalidParameterException / InvalidS3ObjectException / ProvisionedThroughputExceededException / UnsupportedDocumentException (client, 400) and InternalServerError / ThrottlingException (server, 500). Geometry is "information about where the following items are located on a document page: detected page, text, key-value pairs, tables, table cells, and selection elements"; Geometry$BoundingBox is "an axis-aligned coarse representation of the location of the recognized item on the document page", and BoundingBox documents the upper-left corner of the image as origin (0,0) with Left/Top/Width/Height as ratios of the overall document page width/height (its own example: a 700x200 page whose box top-left is at 350x50 px returns Left 0.5, Top 0.25; a 70 px wide box returns Width 0.1). Geometry$Polygon is "within the bounding box, a fine-grained polygon around the recognized item", so each Point{X,Y} is a corner of that item's own marks, lies on or inside that item's BoundingBox, and the list traverses the item at the orientation the page was read at. Geometry$RotationAngle "provides a numerical value corresponding to the rotation of the WORD block. Possible values are 0, 90, 180, and 270". Block$Confidence targets Percent @range 0..100 and is "the confidence score that Amazon Textract has in the accuracy of the recognized text and the accuracy of the geometry points around the recognized text". Block$Text is "the word or line of text that's recognized by Amazon Textract". Block$BlockType documents PAGE as containing "a list of the LINE Block objects that are detected on a document page". The requirement is general and not one recording's floats: for a rasterised page, the PAGE block must report the extent of the detected page (the sheet the marks stand on within the submitted raster), each LINE/WORD block's BoundingBox and Polygon must be the normalised extent and outline of that block's OWN ink, RotationAngle must be the measured quarter turn, Confidence must be the measured score in [0,100], and Text must be the recognised word or line.

Emulator: the PAGE block is served the whole raster rather than the detected page, and every line/word is served off a fixed character grid that ignores the submitted pixels. $.Blocks[0] (PAGE) comes back BoundingBox Left 0.0, Top 0.0, Width 1.0, Height 1.0 with Polygon (0,0),(1,0),(1,1),(0,1) — the entire canvas — where the recording reports a detected-page rectangle strictly inside the raster (Left 0.011839513666927814, Top 0.10043054074048996, Width 0.8971883058547974, Height 0.875543475151062) whose polygon is traversed from the corner the characters were read from rather than from (0,0). The line and word blocks report repeated grid fractions reused across unrelated blocks (Left 0.035555556416511536 = 1.6/45, Height 0.1733333319425583 = 13/75, Width 0.2733333706855774, Polygon X 0.041111111640930176 / 0.30888888239860535) against measured values in the recording (Blocks[1] Left 0.03252305090427399, Top 0.21599966287612915, Width 0.27597329020500183, Height 0.1828515976667404; Polygon[0] X 0.3084963262081146, Y 0.398851215839386). Confidence is a page-level generated number, not a measurement: $.Blocks[1].Confidence came back 89.87938690185547 against a recorded 99.9255599975586. The divergence also covers $.Blocks[1].Text and $.Blocks[2].Text, $.Blocks[2].Geometry.RotationAngle, and continues through $.Blocks[3] and beyond, so the recognised text, the reported quarter turn and the geometry are all coming from the layout rather than from the page.

Why: geometry is the reason a client calls DetectDocumentText rather than reading flat text — it multiplies Left/Top/Width/Height by the page's pixel size and then redacts, highlights, crops or re-flows that region, and it thresholds on Confidence to admit or reject a block. A PAGE box of the whole canvas makes every client-side coordinate transform that normalises against the detected page wrong by the sheet's own offset and scale, and stock per-word boxes put the client's redaction box over the wrong ink. All of it arrives as a 200 that passes every schema, range and ordering check the client can make, so there is no error signal and nothing to cross-check against. A client that un-rotates by RotationAngle rotates by the wrong quarter turn.

Fix: the block-assembly and page-layout path of the textract crate's state module. The PAGE block's geometry must come from the measured detected page instead of falling back to the whole raster, and line/word regions and confidences must come from the raster reader's measurements instead of the character grid, with the grid used only when there is genuinely no measurement at all rather than served as the answer.

Traces: textract-sync-text-detection-and-document-analysis#task#1 (DetectDocumentText, 200 -> 200, body-value mismatch only). No diverging HTTP status, error code or error message in this cause, so there is no error wording to reproduce. File/line citations are under Evidence.

=== Cause 2 of 2: AnalyzeDocument (fixture textract-sync-text-detection-and-document-analysis, step task#2) ===

AWS: Smithy (same model). AnalyzeDocument input {Document required, FeatureTypes required, HumanLoopConfig, QueriesConfig, AdaptersConfig}; output {DocumentMetadata, Blocks: BlockList, HumanLoopActivationOutput, AnalyzeDocumentModelVersion}; modeled errors AccessDeniedException / BadDocumentException / DocumentTooLargeException / InvalidParameterException / InvalidS3ObjectException / ProvisionedThroughputExceededException / UnsupportedDocumentException (400), HumanLoopQuotaExceededException (402), InternalServerError / ThrottlingException (500). The Geometry, BoundingBox, Polygon, RotationAngle, Confidence and Text requirements are the ones quoted under Cause 1. In addition, Block$BlockType (enum including PAGE, LINE, WORD, KEY_VALUE_SET, TABLE, CELL, SELECTION_ELEMENT, MERGED_CELL, TITLE, QUERY, QUERY_RESULT, SIGNATURE, TABLE_TITLE, TABLE_FOOTER, LAYOUT_*) documents KEY_VALUE_SET as storing "the KEY and VALUE Block objects for linked text that's detected on a document page. Use the EntityType field to determine if a KEY_VALUE_SET object is a KEY Block object or a VALUE Block object"; Block$EntityTypes (enum KEY, VALUE, COLUMN_HEADER, TABLE_TITLE, TABLE_SECTION_TITLE, TABLE_FOOTER, TABLE_SUMMARY, STRUCTURED_TABLE, SEMI_STRUCTURED_TABLE) distinguishes KEY from VALUE for FORMS analysis; Block$TextType (enum HANDWRITING, PRINTED) is "the kind of text that Amazon Textract has detected"; Block$Relationships is "a list of relationship objects that describe how blocks are related to each other" — a LINE carries CHILD to the WORDs that make it up, a KEY carries VALUE to its VALUE block — with Relationship{Type, Ids}. So for the FeatureTypes requested, WHICH feature blocks exist, what kind each one is, whether a KEY_VALUE_SET is a KEY or a VALUE, and which blocks each one points at must be enumerated from the structure actually detected on the submitted page, and each feature block must span exactly the words it was read from.

Emulator: the same page-independent layout is served, and the analysis-only block set is produced from a template. $.Blocks[0] (PAGE) comes back BoundingBox 0.0 / 0.0 / 1.0 / 1.0 with Polygon (0,0),(1,0),(1,1),(0,1) against a recorded detected-page rectangle of Left 0.009066186845302582, Top 0.011760788038372992, Width 0.9776000380516052, Height 0.9818877577781676 whose polygon corners are the sheet's own slightly-skewed corners (X 0.010326294228434564, 0.986666202545166, 0.9859458804130554, 0.009066186845302582), not axis-aligned canvas corners. Line and word blocks again report grid fractions (Blocks[1] Left 0.03333333507180214 = 1/30, Top 0.23333333432674408, Width 0.3777777850627899, Height 0.1733333319425583; Polygon[0] X 0.04333333298563957) against measured values in the recording (Left 0.032841674983501434, Top 0.2324480265378952, Width 0.3802343904972077, Height 0.1839762181043625; Polygon[0] X 0.03307491913437843). Confidence is generated ($.Blocks[1].Confidence 82.78224182128906 against a recorded 94.70218658447266). Beyond coordinates the replay reports value_mismatch on $.Blocks[1..3].Text, $.Blocks[4].BlockType, $.Blocks[4].TextType, $.Blocks[4].Geometry.RotationAngle, $.Blocks[5].EntityTypes[0], $.Blocks[5].Relationships[0].Type, $.Blocks[5].Relationships[1] and on into $.Blocks[6]: the emulator decides which feature blocks exist, what kind each is, whether it is a KEY or a VALUE and which blocks it links to from its own line-splitting heuristics rather than from the page's detected structure.

Why: a client walks Relationships while switching on BlockType and EntityTypes to pair KEY with VALUE, to read a CELL or to resolve a QUERY, and multiplies the geometry by the page's pixel size to redact or extract the region. With a canvas-sized PAGE box, stock per-block boxes and an invented feature set, the client builds a key/value map that is not in the document and operates on the wrong region of the page, all behind a 200 that passes every schema and enum check it can make — so a downstream extraction pipeline silently produces wrong field values with no error to fall back on.

Fix: the AnalyzeDocument response assembly in the textract crate's state module — the PAGE geometry source, the per-block region/confidence source, and the FeatureTypes-driven derivation that emits KEY_VALUE_SET / TABLE / CELL / SELECTION_ELEMENT blocks with their BlockType, TextType, EntityTypes and Relationships. Feature blocks must be enumerated and linked from the page's detected structure and each span exactly the words it was read from; the character grid must be a last-resort fallback, not the served answer.

Traces: textract-sync-text-detection-and-document-analysis#task#2 (AnalyzeDocument, 200 -> 200, body-value mismatch only). No diverging HTTP status, error code or error message in this cause either.

=== Notes ===

Note on values: every float, text value and enum quoted above is one recording's numbers filling the template. The requirement is the normalisation, measurement and derivation rules stated under AWS, not these particular numbers. Confidence in particular is not reproducible between replays of the same fixture, which is itself evidence that it is generated per response rather than measured; the requirement is that it be the measured score, not any specific number.

Already-filed context: the replay reports BOTH clusters with stub_path "" and owned_by [] — no filed issue carries their replay key, so nothing gates these steps. Two open issues describe this same class and even name these steps in their own front matter: 20261130T072924Z-textract-detectdocumenttext-serves-character-grid-geometry-and-a.md (DetectDocumentText, task#1) and 20261126T113734Z-textract-analyzedocument-serves-character-grid-geometry-and-templated.md (AnalyzeDocument, task#2), with 20261125T053817Z-textract-sync-blocks-report-character-grid-geometry-and.md as earlier context. Those were written against an emulator whose PAGE block reported its first child's box; the emulator now reports the whole raster (0,0,1,1) instead, so the divergence key moved and replay no longer treats them as owning these clusters. This issue exists to carry the current replay key for both steps and should be closed together with them. The open issues 20261030T113700Z-textract-detectdocumenttext-positive-control-after-a-rejected-corrupt-image.md and 20261130T063509Z-textract-raster-reading-diverges-on-three-paths-recognised.md concern recognised glyph TEXT only, not PAGE extent, polygon ordering, RotationAngle, Confidence or feature-block classification.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator booted from this checkout: emulator_up true (/__admin/health answered 200 and the :33143 data listener accepts), bootstrap_signal false, 16 fixtures replayed, 73 steps total, 50 passed, 23 mismatched, 0 errored, 0 blocked, 18 not_implemented, score_pct 68.5, divergence_count 4.

Cause 1 cluster: fixture_id textract-sync-text-detection-and-document-analysis, step_key task#1, service textract, operation DetectDocumentText, verdict mismatch, expected_status 200, actual_status 200, stub_path "" (empty), owned_by [] (empty), affected ["textract-sync-text-detection-and-document-analysis#task#1"], affected_count 1.

Diffs (expected = recorded AWS, got = emulator):
  $.Blocks[0].Geometry.BoundingBox.Height: expected 0.875543475151062,    got 1.0
  $.Blocks[0].Geometry.BoundingBox.Left:   expected 0.011839513666927814, got 0.0
  $.Blocks[0].Geometry.BoundingBox.Top:    expected 0.10043054074048996,  got 0.0
  $.Blocks[0].Geometry.BoundingBox.Width:  expected 0.8971883058547974,   got 1.0
  $.Blocks[0].Geometry.Polygon[0].{X,Y}:   expected 0.9090278148651124 / 0.975973904132843,   got 0.0 / 0.0
  $.Blocks[0].Geometry.Polygon[1].{X,Y}:   expected 0.011839591898024082 / 0.9759740233421326, got 1.0 / 0.0
  $.Blocks[0].Geometry.Polygon[2].{X,Y}:   expected 0.011839513666927814 / 0.10043059289455414, got 1.0 / 1.0
  $.Blocks[0].Geometry.Polygon[3].{X,Y}:   expected 0.9090277552604676 / 0.10043054074048996, got 0.0 / 1.0
  $.Blocks[1].Confidence: expected 99.9255599975586, got 89.87938690185547
  $.Blocks[1].Geometry.BoundingBox.{Height,Left,Top,Width}: expected 0.1828515976667404 / 0.03252305090427399 / 0.21599966287612915 / 0.27597329020500183, got 0.1733333319425583 / 0.035555556416511536 / 0.23333333432674408 / 0.2733333706855774
  $.Blocks[1].Geometry.Polygon[0].{X,Y}: expected 0.3084963262081146 / 0.398851215839386, got 0.041111111640930176 / 0.23333333432674408
  $.Blocks[1].Geometry.Polygon[1].X: expected 0.03252306953072548, got 0.30888888239860535
The cluster's divergence_key continues through $.Blocks[1].Geometry.Polygon[1..3].{X,Y}, $.Blocks[1].Text, $.Blocks[2].Confidence, $.Blocks[2].Geometry.BoundingBox.*, $.Blocks[2].Geometry.Polygon[0..3].{X,Y}, $.Blocks[2].Geometry.RotationAngle, $.Blocks[2].Text and on into $.Blocks[3].

Cause 2 cluster: fixture_id textract-sync-text-detection-and-document-analysis, step_key task#2, service textract, operation AnalyzeDocument, verdict mismatch, expected_status 200, actual_status 200, stub_path "" (empty), owned_by [] (empty), affected ["textract-sync-text-detection-and-document-analysis#task#2"], affected_count 1.

Diffs (expected = recorded AWS, got = emulator):
  $.Blocks[0].Geometry.BoundingBox.Height: expected 0.9818877577781676,   got 1.0
  $.Blocks[0].Geometry.BoundingBox.Left:   expected 0.009066186845302582, got 0.0
  $.Blocks[0].Geometry.BoundingBox.Top:    expected 0.011760788038372992, got 0.0
  $.Blocks[0].Geometry.BoundingBox.Width:  expected 0.9776000380516052,   got 1.0
  $.Blocks[0].Geometry.Polygon[0].{X,Y}:   expected 0.010326294228434564 / 0.011760788038372992, got 0.0 / 0.0
  $.Blocks[0].Geometry.Polygon[1].{X,Y}:   expected 0.986666202545166 / 0.01344684325158596,   got 1.0 / 0.0
  $.Blocks[0].Geometry.Polygon[2].{X,Y}:   expected 0.9859458804130554 / 0.9936485290527344,   got 1.0 / 1.0
  $.Blocks[0].Geometry.Polygon[3].{X,Y}:   expected 0.009066186845302582 / 0.9934206008911132, got 0.0 / 1.0
  $.Blocks[1].Confidence: expected 94.70218658447266, got 82.78224182128906
  $.Blocks[1].Geometry.BoundingBox.{Height,Left,Top,Width}: expected 0.1839762181043625 / 0.032841674983501434 / 0.2324480265378952 / 0.3802343904972077, got 0.1733333319425583 / 0.03333333507180214 / 0.23333333432674408 / 0.3777777850627899
  $.Blocks[1].Geometry.Polygon[0].{X,Y}: expected 0.03307491913437843 / 0.2324480265378952, got 0.04333333298563957 / 0.23333333432674408
  $.Blocks[1].Geometry.Polygon[1].X: expected 0.4130760729312897, got 0.41111111640930176
The cluster's divergence_key continues through $.Blocks[1].Text, $.Blocks[2].{Confidence,Text} and Geometry.*, $.Blocks[3].{Confidence,Text} and Geometry.*, $.Blocks[4].BlockType, $.Blocks[4].TextType, $.Blocks[4].Geometry.RotationAngle, $.Blocks[5].EntityTypes[0], $.Blocks[5].Relationships[0].Type, $.Blocks[5].Relationships[1] and $.Blocks[6].

Three observations that identify the fault rather than the values:
1. The emulator's PAGE box is the whole canvas (Left 0, Top 0, Width 1, Height 1) with axis-aligned (0,0),(1,0),(1,1),(0,1) corners on BOTH operations, while each recording reports a detected-page rectangle strictly inside the raster with slightly skewed corners. The PAGE geometry is therefore not measured: in services/service-com-amazonaws-textract-textract/src/state.rs:2529-2537 the PAGE region is built from content.detected_page(page_index).unwrap_or(&ocr::Rect::whole_page()), so when the raster reader detects no sheet the whole-raster fallback is served as the answer.
2. The line/word constants are grid fractions reused across unrelated blocks (1/30 = 0.03333333507180214, 13/75 = 0.1733333319425583, 0.3777777850627899, 0.041111111640930176), i.e. the character-grid fallback is answering instead of the measured regions: services/service-com-amazonaws-textract-textract/src/state.rs:2337-2340 takes Region::of_box(bounding_box(index, column, chars), rotation) whenever no measured word lines up, state.rs:2406-2412 does the same for a LINE, and state.rs:2341-2342 falls back to the page-level content.confidence for the block's Confidence — which is why Blocks[1].Confidence is a generated number and is not stable between replays of the same fixture.
3. On task#2 the divergence extends past coordinates into $.Blocks[4].BlockType, $.Blocks[4].TextType, $.Blocks[5].EntityTypes[0], $.Blocks[5].Relationships[0].Type, $.Blocks[5].Relationships[1] and $.Blocks[6], so the analysis-only block set is derived from line-splitting heuristics (services/service-com-amazonaws-textract-textract/src/state.rs:2499-2508 feature dispatch, :2551-2591 form_blocks emitting KEY/VALUE KEY_VALUE_SET pairs with their VALUE/CHILD relationships) rather than from structure detected on the page — the blocks are mis-typed and mis-linked, not merely misplaced.

No diverging HTTP status, error code or error message in either cause: both are 200 -> 200 with body values only.

Model evidence used: smithy_query on services/service-com-amazonaws-textract-textract/smithy-model/com-amazonaws-textract-textract.json for operations DetectDocumentText and AnalyzeDocument and for shapes Geometry, BoundingBox, Point and Block.

## Steps to Reproduce
1. Clone this checkout, build and boot the emulator, and replay the simparity-wire-aws-v1 wire corpus (replay_wire_corpus). Confirm emulator_up is true and bootstrap_signal is false, so the emulator really is serving the corpus.
2. Cause 1 — replay fixture textract-sync-text-detection-and-document-analysis, step task#1 (DetectDocumentText over the fixture's document). Observe HTTP 200 with a structurally valid BlockList and compare the body against the recording field by field: $.Blocks[*].Geometry.BoundingBox.{Left,Top,Width,Height}, $.Blocks[*].Geometry.Polygon[*].{X,Y}, $.Blocks[*].Geometry.RotationAngle, $.Blocks[*].Confidence and $.Blocks[*].Text all diverge.
3. Inspect $.Blocks[0] (PAGE): its BoundingBox is 0/0/1/1 with axis-aligned canvas corners instead of the detected page rectangle inside the raster, and its Polygon does not start at the corner the characters were read from. Multiply Left/Top/Width/Height by the submitted page's pixel dimensions and confirm it reports the whole image rather than the detected sheet.
4. Inspect a LINE/WORD block: the same constants (1/30, 13/75, 0.3777…, 0.0411…) recur across unrelated blocks, i.e. the character-grid fallback at services/service-com-amazonaws-textract-textract/src/state.rs:2337-2340 (word) and :2406-2412 (line) is answering instead of the raster reader's measurements.
5. Replay the same step twice and compare $.Blocks[1].Confidence between runs: it changes, confirming it is generated (the content.confidence fallback at state.rs:2341-2342) rather than measured.
6. Cause 2 — replay fixture textract-sync-text-detection-and-document-analysis, step task#2 (AnalyzeDocument over the fixture's document with the fixture's FeatureTypes). Observe the same 0/0/1/1 PAGE box, the same grid constants on line/word blocks, and a generated $.Blocks[1].Confidence.
7. Still on task#2, walk the feature blocks: observe divergence on $.Blocks[4].BlockType and $.Blocks[4].TextType, on $.Blocks[5].EntityTypes[0] (KEY vs VALUE) and on $.Blocks[5].Relationships[0].Type / $.Blocks[5].Relationships[1]; follow Relationships to pair KEY with VALUE and confirm the pairs are not the ones the document implies.
8. After the fix, re-replay BOTH textract-sync-text-detection-and-document-analysis#task#1 (Issue-Trace/Issue-Step) and textract-sync-text-detection-and-document-analysis#task#2 (Issue-Trace-Ids) and require both to pass.
