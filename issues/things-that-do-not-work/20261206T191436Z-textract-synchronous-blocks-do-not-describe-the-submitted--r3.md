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
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*]
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].BlockType
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Confidence
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].EntityTypes[*]
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Geometry.BoundingBox.Height
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Geometry.BoundingBox.Left
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Geometry.BoundingBox.Top
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Geometry.BoundingBox.Width
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Geometry.Polygon[*].X
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Geometry.Polygon[*].Y
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Geometry.RotationAngle
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Relationships[*]
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Relationships[*].Type
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].Text
Issue-Key: textract|AnalyzeDocument|2xx->2xx|$.Blocks[*].TextType
Issue-Commit: af5a378326bf8d0f34408d148a584a850925c892

# Textract synchronous Blocks do not describe the submitted page: synthetic full-page geometry, wrong Confidence, and a diverging FORMS block list

> _Note: this issue was identified against the code base at commit `af5a378326bf8d0f34408d148a584a850925c892`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DetectDocumentText

## Description
This issue carries TWO root causes, both on the synchronous Textract read path and both HTTP 200 responses whose Block payload does not describe the document that was submitted. Neither is a refusal, so neither reopens a refusal-fixing issue, and no error code or error message is involved in either cause (expected status 200, actual status 200 in both).

Related open issues that do NOT cover these causes (the replay reports owned_by: [] for both steps, so neither replay key is carried by any open issue): 20261206T090218Z-textract-analyzedocument-getdocumentanalysis-still-misread-the-submitted-page.md, 20261206T180837Z-textract-ocr-text-layer-substitutes-characters-never-drawn.md, 20261205T030258Z-textract-detectdocumenttext-s3object-source-misclassifies-a-drawn-glyph.md, 20261204T144518Z-textract-async-text-detection-misreads-the-submitted-page.md and 20261030T113700Z-textract-detectdocumenttext-positive-control-after-a-rejected-corrupt-image.md all carry per-glyph OCR *text* substitution on other (behavioral) checks. Cause 1 below is a pure Geometry/Confidence defect on a step whose Block.Text matches exactly, which none of them describes.

--- Cause 1 of 2: DetectDocumentText returns synthetic, grid-derived Geometry and Confidence instead of values measured from the page. Fixture textract-sync-text-detection-and-document-analysis, step task#1.

AWS: Smithy (services/service-com-amazonaws-textract-textract/smithy-model/com-amazonaws-textract-textract.json). DetectDocumentText output {Blocks: BlockList, DocumentMetadata, DetectDocumentTextModelVersion}. Block$Geometry is "The location of the recognized text on the image. It includes an axis-aligned, coarse bounding box that surrounds the text, and a finer-grain polygon"; Geometry$BoundingBox is "An axis-aligned coarse representation of the location of the recognized item on the document page", whose Left/Top/Width/Height are documented as ratios of the overall page width/height with the image's upper-left corner as origin (0,0); Geometry$Polygon is "Within the bounding box, a fine-grained polygon around the recognized item"; Geometry$RotationAngle is "a numerical value corresponding to the rotation of the WORD block. Possible values are 0, 90, 180, and 270"; Block$Confidence (Percent, @range 0..100) is "The confidence score that Amazon Textract has in the accuracy of the recognized text and the accuracy of the geometry points around the recognized text". The requirement is general and independent of any one recording: every Block's BoundingBox and Polygon are measured from the marks actually found on the rendered page, so a PAGE block's box bounds the detected content (it is NOT unconditionally the whole page), a LINE/WORD box bounds exactly that line/word, the Polygon's points are the corners of that item in the page's own orientation (so a skewed/rotated page yields a polygon that is not the axis-aligned box corners, and the WORD blocks carry a RotationAngle consistent with it), and Confidence reflects the recogniser's own certainty for that item rather than a constant.

Emulator: HTTP 200 with the right block count, the right BlockTypes and — on this step — the right Block.Text (no $.Blocks[*].Text or $.Blocks[*].BlockType key diverges), but every Geometry and every text-block Confidence diverges. The PAGE block (Blocks[0]) is returned with the degenerate full-page box Left=0.0, Top=0.0, Width=1.0, Height=1.0 and the axis-aligned polygon (0,0),(1,0),(1,1),(0,1), where the recording has a box inset to the detected content (Left 0.011839513666927814, Top 0.10043054074048996, Width 0.8971883058547974, Height 0.875543475151062) and a polygon whose first point is not that box's top-left corner at all ((0.9090278148651124, 0.975973904132843)) because the page is read in its own orientation. The LINE/WORD blocks are placed on a coarse fixed grid rather than measured: Blocks[1] comes back Left=0.035555556416511536, Top=0.23333333432674408, Width=0.2733333110809326, Height=0.1733333319425583 against a recorded Left 0.03252305090427399, Top 0.21599966287612915, Width 0.27597329020500183, Height 0.1828515976667404, and its Polygon point order differs as well (Polygon[0].X 0.041111111640930176 against the recorded 0.3084963262081146). Confidence is likewise synthetic: Blocks[1] 89.87938690185547 against the recorded 99.9255599975586, and Blocks[2]/Blocks[3] diverge the same way, together with their Geometry.RotationAngle. The emulator's values are all exact multiples of a 1/90-style grid step (0.1733333319425583, 0.2733333110809326, 0.041111111640930176), which is the signature of coordinates synthesized from a layout constant instead of derived from the decoded raster. All numbers quoted here are this recording's examples; the defect is that the geometry and confidence are not functions of the document at all.

Why: a client calls DetectDocumentText to find out WHERE text is, not only what it says — bounding boxes drive cropping, redaction, click-to-source highlighting, reading-order and column reconstruction, table/field association by position, and coordinate mapping back onto the original pixels. A PAGE box of 0,0,1,1 asserts the content fills the page, so any caller computing margins, deskew or content extent gets a wrong answer; grid-snapped line/word boxes land on the wrong pixels, so a redaction box misses the text it was meant to cover and a crop returns the neighbouring words; a polygon emitted in a different point order than AWS uses makes corner-indexed consumers (polygon[0] as top-left) draw a transposed quadrilateral; and a constant-looking Confidence makes confidence thresholding meaningless — low-certainty text passes a 95% gate and well-recognised text fails it. Nothing in the response signals any of this: the status is 200 and the shape validates.

Fix: the shared block-derivation component the handler calls — crate::state::blocks(&key, &content, FeatureSet) in services/service-com-amazonaws-textract-textract/src/state.rs, specifically the Geometry (BoundingBox, Polygon, RotationAngle) and Confidence construction for PAGE/LINE/WORD blocks, which must be computed from the decoded page raster and the recogniser's per-item certainty. Not the DetectDocumentText handler's validation, source resolution, error mapping or serializer: the document read, the refusal paths, DocumentMetadata, the block tree and the Text on this step are all correct.

Traces: textract-sync-text-detection-and-document-analysis#task#1 (DetectDocumentText, mismatch, expected 200 / actual 200; diverging members $.Blocks[0..3].Geometry.BoundingBox.{Left,Top,Width,Height}, $.Blocks[0..3].Geometry.Polygon[0..3].{X,Y}, $.Blocks[2..3].Geometry.RotationAngle, $.Blocks[1..3].Confidence). Handler: services/service-com-amazonaws-textract-textract/src/ops/detect_document_text.rs line 265 (the blocks(...) call).

--- Cause 2 of 2: AnalyzeDocument carries the same synthetic Geometry/Confidence AND its analysis block list diverges in composition — BlockType, Text, TextType, EntityTypes and Relationships from index 4 on. Fixture textract-sync-text-detection-and-document-analysis, step task#2.

AWS: Smithy (same model). AnalyzeDocument output {DocumentMetadata, Blocks: BlockList, HumanLoopActivationOutput, AnalyzeDocumentModelVersion}. Block$BlockType enumerates the types a text-analysis call returns (PAGE, KEY_VALUE_SET, WORD, LINE, TABLE, CELL, SELECTION_ELEMENT, ...); Block$EntityTypes documents that FORMS analysis returns KEY and VALUE and that "EntityTypes isn't returned by DetectDocumentText"; Block$Relationships is "A list of relationship objects that describe how blocks are related to each other"; Block$Text is "The word or line of text that's recognized by Amazon Textract"; Block$TextType is "The kind of text that Amazon Textract has detected. Can check for handwritten text and printed text." Geometry/BoundingBox/Polygon/Confidence are the same shapes and carry the same requirement as in Cause 1. The requirement: for a given document and FeatureTypes, the returned Blocks are the analysis of THAT page — the same sequence of block types, each with the text actually drawn, the entity typing the FORMS/TABLES analysis of that page produces, the relationship edges that link those blocks, and geometry measured from the page.

Emulator: HTTP 200, but on top of the Cause 1 geometry/confidence defect (Blocks[0] PAGE returned as 0,0,1,1 where the recording has Left 0.009066186845302582, Top 0.011760788038372992, Width 0.9776000380516052, Height 0.9818877577781676; Blocks[1] Confidence 82.30089569091797 against the recorded 94.70218658447266; the same 1/90-grid box and polygon values throughout) the block list itself stops agreeing with the recording from index 4 onward: $.Blocks[1].Text, $.Blocks[2].Text and $.Blocks[3].Text diverge, $.Blocks[4].BlockType, $.Blocks[4].Text and $.Blocks[4].TextType diverge (a block of a different type occupies that position), $.Blocks[5].EntityTypes[0] diverges (the FORMS KEY/VALUE tagging of that block is not the one the page produces), $.Blocks[5].Relationships[0].Type and $.Blocks[5].Relationships[1] diverge (the relationship edge type is wrong and the edge list has a different length), and $.Blocks[6] diverges as a whole block. So the analysis is not a different rendering of the same structure — the composition, typing and linkage of the KEY_VALUE_SET/WORD blocks differ.

Why: a client calls AnalyzeDocument with FORMS/TABLES precisely to walk the Blocks graph — find the KEY block, follow its VALUE relationship, read the child WORD blocks, and place each on the page by its BoundingBox. When the entity typing and the relationship edges are not the page's, that walk resolves to the wrong value or dead-ends; when a block at a position has a different BlockType than AWS returns, index- or type-driven consumers skip or misread it; when Text diverges, extracted field values are characters the document does not contain; and when geometry is synthetic, every positional join (key-to-value by proximity, cell-to-table, redaction of an extracted field) lands on the wrong region. All of it arrives as a 200 with a structurally valid body, so a caller has no signal to distrust it.

Fix: the same shared crate::state::blocks derivation in services/service-com-amazonaws-textract-textract/src/state.rs, in its analysis FeatureSet path — the Geometry/Confidence construction (as in Cause 1) plus the block-list assembly that decides BlockType, Text, TextType, EntityTypes and the Relationships edges for the FORMS/TABLES block graph. Not the AnalyzeDocument handler's authorization, document-source resolution, FeatureTypes validation or serializer, and not DocumentMetadata, which match.

Traces: textract-sync-text-detection-and-document-analysis#task#2 (AnalyzeDocument, mismatch, expected 200 / actual 200; diverging members $.Blocks[0..6].Geometry.*, $.Blocks[1..6].Confidence, $.Blocks[1..4].Text, $.Blocks[4].BlockType, $.Blocks[4].TextType, $.Blocks[5].EntityTypes[0], $.Blocks[5].Relationships[0].Type, $.Blocks[5].Relationships[1], $.Blocks[6]).

## Evidence
Wire corpus simparity-wire-aws-v1 replayed against the emulator booted from this checkout: 16 fixtures replayed, 73 steps total, 61 passed, 12 mismatched, 0 errored, 0 blocked, score 83.6%, bootstrap_signal false (the emulator was serving: /__admin/health answered 200 and the data listener accepted), divergence_count 2. Both divergences are service=textract, both carry stub_path "" and owned_by [] (so neither is already filed, and neither is blocked by an unimplemented operation). The remaining mismatched steps are accounted for by not_implemented=10, whose issues are filed by the replayer.

[mismatch] fixture textract-sync-text-detection-and-document-analysis, step task#1, operation DetectDocumentText, expected_status 200, actual_status 200, affected_count 1.
  Diverging members (verdict value_mismatch on every one; expected -> actual):
    $.Blocks[0].Geometry.BoundingBox.Left   0.011839513666927814 -> 0.0
    $.Blocks[0].Geometry.BoundingBox.Top    0.10043054074048996  -> 0.0
    $.Blocks[0].Geometry.BoundingBox.Width  0.8971883058547974   -> 1.0
    $.Blocks[0].Geometry.BoundingBox.Height 0.875543475151062    -> 1.0
    $.Blocks[0].Geometry.Polygon[0].X/Y     0.9090278148651124 / 0.975973904132843 -> 0.0 / 0.0
    $.Blocks[0].Geometry.Polygon[1].X/Y     0.011839591898024082 / 0.9759740233421326 -> 1.0 / 0.0
    $.Blocks[0].Geometry.Polygon[2].X/Y     0.011839513666927814 / 0.10043059289455414 -> 1.0 / 1.0
    $.Blocks[0].Geometry.Polygon[3].X/Y     0.9090277552604676 / 0.10043054074048996 -> 0.0 / 1.0
    $.Blocks[1].Confidence                  99.9255599975586     -> 89.87938690185547
    $.Blocks[1].Geometry.BoundingBox.Left   0.03252305090427399  -> 0.035555556416511536
    $.Blocks[1].Geometry.BoundingBox.Top    0.21599966287612915  -> 0.23333333432674408
    $.Blocks[1].Geometry.BoundingBox.Width  0.27597329020500183  -> 0.2733333110809326
    $.Blocks[1].Geometry.BoundingBox.Height 0.1828515976667404   -> 0.1733333319425583
    $.Blocks[1].Geometry.Polygon[0].X       0.3084963262081146   -> 0.041111111640930176
    $.Blocks[1].Geometry.Polygon[0].Y       0.398851215839386    -> 0.23333333432674408
    $.Blocks[1].Geometry.Polygon[1].X       0.03252306953072548  -> 0.30888888239860535
    ... and the same class of divergence on $.Blocks[1..3].Confidence, $.Blocks[1..3].Geometry.BoundingBox.*, $.Blocks[1..3].Geometry.Polygon[0..3].{X,Y} and $.Blocks[2..3].Geometry.RotationAngle (full member list in the cluster's divergence_key).
  NOT diverging: no $.Blocks[*].Text, $.Blocks[*].BlockType, $.Blocks[*].Id or DocumentMetadata member appears in the cluster — the block tree and the recognised text are correct on this step, which isolates the fault to geometry and confidence.

[mismatch] fixture textract-sync-text-detection-and-document-analysis, step task#2, operation AnalyzeDocument, expected_status 200, actual_status 200, affected_count 1.
  Diverging members (expected -> actual):
    $.Blocks[0].Geometry.BoundingBox.Left   0.009066186845302582 -> 0.0
    $.Blocks[0].Geometry.BoundingBox.Top    0.011760788038372992 -> 0.0
    $.Blocks[0].Geometry.BoundingBox.Width  0.9776000380516052   -> 1.0
    $.Blocks[0].Geometry.BoundingBox.Height 0.9818877577781676   -> 1.0
    $.Blocks[0].Geometry.Polygon[0..3].{X,Y} the page-oriented quadrilateral (e.g. 0.010326294228434564 / 0.011760788038372992, 0.986666202545166 / 0.01344684325158596, 0.9859458804130554 / 0.9936485290527344, 0.009066186845302582 / 0.9934206008911132) -> the axis-aligned unit square (0,0),(1,0),(1,1),(0,1)
    $.Blocks[1].Confidence                  94.70218658447266    -> 82.30089569091797
    $.Blocks[1].Geometry.BoundingBox.Left   0.032841674983501434 -> 0.03333333507180214
    $.Blocks[1].Geometry.BoundingBox.Top    0.2324480265378952   -> 0.23333333432674408
    $.Blocks[1].Geometry.BoundingBox.Width  0.3802343904972077   -> 0.3777777850627899
    $.Blocks[1].Geometry.BoundingBox.Height 0.1839762181043625   -> 0.1733333319425583
    $.Blocks[1].Geometry.Polygon[0].X       0.03307491913437843  -> 0.04333333298563957
  Beyond geometry/confidence the cluster also lists, as diverging members: $.Blocks[1].Text, $.Blocks[2].Text, $.Blocks[3].Text, $.Blocks[4].BlockType, $.Blocks[4].Text, $.Blocks[4].TextType, $.Blocks[4].Geometry.RotationAngle, $.Blocks[5].EntityTypes[0], $.Blocks[5].Relationships[0].Type, $.Blocks[5].Relationships[1] and $.Blocks[6] (whole block), plus Confidence/Geometry on Blocks[2] through Blocks[6].

Only the fixed structure of these responses is a requirement; the individual coordinates, confidences and texts above are this recording's values and are quoted to show the class of divergence (degenerate 0,0,1,1 page box; grid-snapped 1/90-step coordinates; reordered polygon points; synthetic confidences; a block list whose typing and relationships are not the page's). No request id, clock value or generated id is part of either cluster.

## Steps to Reproduce
1. Clone this checkout and build/boot the emulator from it (the replay harness does this; /__admin/health answers 200 and the data listener accepts).
2. Replay the simparity-wire-aws-v1 wire corpus and look at fixture textract-sync-text-detection-and-document-analysis.
3. Cause 1 — step task#1 calls DetectDocumentText on the fixture's document. Compare the recorded and served responses member by member: the PAGE block (Blocks[0]) comes back with BoundingBox Left=0.0/Top=0.0/Width=1.0/Height=1.0 and Polygon (0,0),(1,0),(1,1),(0,1) instead of a box inset to the detected content and a page-oriented polygon, and every LINE/WORD block's BoundingBox, Polygon, RotationAngle and Confidence differ while its BlockType and Text match. Note the served coordinates are multiples of a fixed grid step (0.1733333319425583, 0.2733333110809326, 0.041111111640930176), confirming they are synthesized rather than measured.
4. Submit other documents with content occupying different regions of the page (and a visibly skewed/rotated page) through the same operation: the PAGE box stays 0,0,1,1 and the word boxes stay on the same grid, which shows the geometry is not a function of the document.
5. Cause 2 — step task#2 calls AnalyzeDocument on the same fixture. Observe the same degenerate/grid geometry and synthetic Confidence, and in addition that the block list diverges from index 4 on: Blocks[4] has a different BlockType/Text/TextType, Blocks[5].EntityTypes[0] and Blocks[5].Relationships (edge type and edge count) are not the page's FORMS structure, and Blocks[6] differs as a whole block.
6. Walk the served AnalyzeDocument graph the way a client does — find the KEY block, follow its VALUE relationship, read the child WORDs and place each by its BoundingBox — and confirm it does not resolve to the page's key/value pairs or to the correct pixel regions.
7. After the fix, re-replay textract-sync-text-detection-and-document-analysis#task#1 and #task#2; both steps must pass with no diverging members, i.e. Geometry (BoundingBox, Polygon point values AND their order, RotationAngle) and Confidence derived from the decoded page, and the AnalyzeDocument block list matching in BlockType, Text, TextType, EntityTypes and Relationships.
