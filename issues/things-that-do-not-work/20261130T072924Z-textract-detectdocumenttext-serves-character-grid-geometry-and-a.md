Issue-Source: trace-sweep-divergence
Issue-Trace: textract-sync-text-detection-and-document-analysis
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: textract-sync-text-detection-and-document-analysis
Issue-Shape-Id: com.amazonaws.textract#Textract
Issue-Key: textract|DetectDocumentText|2xx->2xx|$.Blocks[*]
Issue-Key: textract|DetectDocumentText|2xx->2xx|$.Blocks[*].Text
Issue-Related: 20261125T053817Z-textract-sync-blocks-report-character-grid-geometry-and.md
Issue-Commit: 211173ea9fbc73d281473be93f15705861c1c902

# Textract DetectDocumentText serves character-grid geometry and a generated confidence instead of the ink measured on the submitted page

> _Note: this issue was identified against the code base at commit `211173ea9fbc73d281473be93f15705861c1c902`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DetectDocumentText

## Description
This issue has ONE cause.

Cause 1 of 1: DetectDocumentText (fixture textract-sync-text-detection-and-document-analysis, step task#1) answers HTTP 200 with a structurally valid BlockList whose per-block Geometry, RotationAngle and Confidence are a stock character-grid layout and a generated score rather than values measured from the page that was submitted. Status, headers and framing match the recording exactly; the entire divergence is in response-body VALUES, which is what makes it silent to a client.

AWS: Smithy (services/service-com-amazonaws-textract-textract/smithy-model/com-amazonaws-textract-textract.json): DetectDocumentText input {Document required}, output {DocumentMetadata, Blocks: BlockList, DetectDocumentTextModelVersion}; modeled errors AccessDeniedException / BadDocumentException / DocumentTooLargeException / InvalidParameterException / InvalidS3ObjectException / ProvisionedThroughputExceededException / UnsupportedDocumentException (client, 400) and InternalServerError / ThrottlingException (server, 500). Geometry is "information about where the following items are located on a document page" and carries BoundingBox, Polygon and RotationAngle. BoundingBox{Left, Top, Width, Height} takes the upper-left corner of the image as origin (0,0); Left/Top are ratios of the overall page width/height and Width/Height are ratios of the page dimensions. Polygon is a list of Point{X, Y} — "within the bounding box, a fine-grained polygon around the recognized item" — so its points are that item's own corners and lie on or inside that item's BoundingBox, traversed at the orientation the page was read at. Geometry$RotationAngle is the rotation of the WORD block (0, 90, 180 or 270). Block$Confidence targets Percent @range 0..100 and is the recogniser's score for the accuracy of the recognized text and of the geometry points around it. The requirement is general, not one recording's floats: for any rasterised page each block's BoundingBox and Polygon must be the normalised extent of that block's OWN ink on that page, a PAGE block must span the content detected on the page rather than the extent of one of its children, RotationAngle must be the measured quarter turn, and Confidence must be the measured score in [0,100].

Emulator: every block comes back on a fixed character grid that ignores the page. Blocks[0] (PAGE) is served Left 0.035555556416511536, Top 0.23333333432674408, Width 0.273333340883255, Height 0.1733333319425583 — a word-sized box — where the recording has a page-spanning one (Left 0.011839513666927814, Top 0.10043054074048996, Width 0.8971883058547974, Height 0.875543475151062), and that box is byte-identical to the emulator's own Blocks[1] box (Left 0.035555556416511536, Top 0.23333333432674408, Height 0.1733333319425583): a PAGE cannot have the extent of one of its own children. The polygon corner order also differs from the recording (emulator X 0.041111111640930176, 0.30888888239860535, 0.30000001192092896, 0.035555556416511536 vs recorded 0.9090278148651124, 0.011839591898024082, 0.011839513666927814, 0.9090277552604676), so the polygon is not a traversal of the recognized item's corners at the page's read orientation. Confidence is a generated number rather than a measurement — Blocks[1].Confidence came back 89.87938690185547 against a recorded 99.9255599975586, and it is not even stable between replays of the same fixture — and RotationAngle diverges on the blocks that carry it. The repeated constants are grid fractions (1/30, 13/75, 41/150 …) reused across unrelated blocks, which identifies the character-grid fallback being served as the answer rather than a measurement path.

Why: geometry is the reason a client calls Textract instead of reading flat text — it multiplies Left/Top/Width/Height by the page's pixel size and then redacts, highlights, crops or re-flows that region. With one stock box per block and a word-sized PAGE box, the client operates on the wrong region of the page while receiving a 200 that passes every schema, range and ordering check it can make, so there is no signal to fall back on. A client that thresholds on Confidence then admits or rejects blocks on a number unrelated to any recognition, and one that un-rotates by RotationAngle rotates by the wrong quarter turn.

Fix: the shared per-page block layout in the textract crate's state module — services/service-com-amazonaws-textract-textract/src/state.rs:2237 (layout_page), where each word's region is taken from the measured marks only when a measured line is present and otherwise from the character grid (:2275), and where a line falls back to the same grid (:2346). The measured path must be the one that answers: per-block extents and confidences must come from the page raster reader and be normalised by the page's own width and height, the PAGE block must span the content detected on the page, and the grid must be used only when there is genuinely no measurement at all instead of being served as the result.

Traces: textract-sync-text-detection-and-document-analysis#task#1 (DetectDocumentText, 200 -> 200, value-only mismatch).

No diverging HTTP status, error code or error message appears in this cause: it is 200 -> 200 with body-value divergence only.

Note on values: every float quoted above is one recording's numbers filling the template, not the requirement. The requirement is the normalisation and measurement rules stated under AWS.

Already-filed context: the replay reports this cluster with owned_by [] and stub_path "", so no filed issue carries its replay key. The open issue 20261125T053817Z-textract-sync-blocks-report-character-grid-geometry-and.md describes this same class and names this step, and 20261126T113734Z-textract-analyzedocument-serves-character-grid-geometry-and-templated.md plus the replay-owned cluster for task#2 cover the AnalyzeDocument path; none of them is reported as owning this cluster, so this issue exists to carry the replay key for DetectDocumentText#task#1 and should be closed together with them. The open issues 20261030T113700Z-textract-detectdocumenttext-positive-control-after-a-rejected-corrupt-image.md and 20261130T063509Z-textract-raster-reading-diverges-on-three-paths-recognised.md are about recognised glyph TEXT, not Geometry, Polygon ordering, RotationAngle or Confidence.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator booted from this checkout: emulator_up true (/__admin/health answered 200 and the :38913 data listener accepts), bootstrap_signal false, 16 fixtures replayed, 73 steps total, 50 passed, 23 mismatched, 0 errored, 0 blocked, 18 not_implemented, score_pct 68.5, divergence_count 4.

Cause 1 cluster: fixture_id textract-sync-text-detection-and-document-analysis, step_key task#1, service textract, operation DetectDocumentText, verdict mismatch, expected_status 200, actual_status 200, stub_path "" (empty), owned_by [] (empty), affected ["textract-sync-text-detection-and-document-analysis#task#1"], affected_count 1.

Diffs (expected = recorded AWS, got = emulator):
  $.Blocks[0].Geometry.BoundingBox.Height: expected 0.875543475151062,    got 0.1733333319425583
  $.Blocks[0].Geometry.BoundingBox.Left:   expected 0.011839513666927814, got 0.035555556416511536
  $.Blocks[0].Geometry.BoundingBox.Top:    expected 0.10043054074048996,  got 0.23333333432674408
  $.Blocks[0].Geometry.BoundingBox.Width:  expected 0.8971883058547974,   got 0.273333340883255
  $.Blocks[0].Geometry.Polygon[0].X: expected 0.9090278148651124,   got 0.041111111640930176
  $.Blocks[0].Geometry.Polygon[0].Y: expected 0.975973904132843,    got 0.23333333432674408
  $.Blocks[0].Geometry.Polygon[1].X: expected 0.011839591898024082, got 0.30888888239860535
  $.Blocks[0].Geometry.Polygon[1].Y: expected 0.9759740233421326,   got 0.23999999463558197
  $.Blocks[0].Geometry.Polygon[2].X: expected 0.011839513666927814, got 0.30000001192092896
  $.Blocks[0].Geometry.Polygon[2].Y: expected 0.10043059289455414,  got 0.40666666626930237
  $.Blocks[0].Geometry.Polygon[3].X: expected 0.9090277552604676,   got 0.035555556416511536
  $.Blocks[0].Geometry.Polygon[3].Y: expected 0.10043054074048996,  got 0.3799999952316284
  $.Blocks[1].Confidence: expected 99.9255599975586, got 89.87938690185547
  $.Blocks[1].Geometry.BoundingBox.{Height,Left,Top,Width}: expected 0.1828515976667404 / 0.03252305090427399 / 0.21599966287612915 / 0.27597329020500183, got 0.1733333319425583 / 0.035555556416511536 / 0.23333333432674408 / 0.2733333706855774
  $.Blocks[1].Geometry.Polygon[0].{X,Y}: expected 0.3084963262081146 / 0.398851215839386, got 0.041111111640930176 / 0.23333333432674408
The cluster's divergence_key continues through $.Blocks[1].Geometry.Polygon[1..3].{X,Y}, $.Blocks[1].Text, $.Blocks[2].Confidence, $.Blocks[2].Geometry.BoundingBox.*, $.Blocks[2].Geometry.Polygon[0..3].{X,Y}, $.Blocks[2].Geometry.RotationAngle, $.Blocks[2].Text and on into $.Blocks[3].

Three observations that identify the fault rather than the values:
1. The emulator's PAGE box (Blocks[0]) is byte-identical to its own Blocks[1] box, while the recorded PAGE box spans the page (Width 0.897 / Height 0.876). A PAGE block cannot have the extent of one of its children.
2. The emulator's repeated constants are grid fractions (0.035555556416511536, 0.1733333319425583, 0.2733333706855774) reused across unrelated blocks, i.e. the character-grid fallback reached at services/service-com-amazonaws-textract-textract/src/state.rs:2275 and :2346 is being served instead of the measured regions from the raster reader.
3. Blocks[1].Confidence is not reproducible across replays of the same fixture (89.87938690185547 this run), so it is generated per response rather than measured from the page.

No diverging HTTP status, error code or error message: 200 -> 200, body values only.

## Steps to Reproduce
1. Clone this checkout, build and boot the emulator, and replay the simparity-wire-aws-v1 wire corpus (replay_wire_corpus). Confirm emulator_up is true and bootstrap_signal is false, so the emulator is actually serving the corpus.
2. Replay fixture textract-sync-text-detection-and-document-analysis, step task#1 — DetectDocumentText over the fixture's document. Compare the response body against the recording field by field. Observe HTTP 200 with a structurally valid BlockList but $.Blocks[*].Geometry.BoundingBox.{Left,Top,Width,Height}, $.Blocks[*].Geometry.Polygon[*].{X,Y}, $.Blocks[*].Geometry.RotationAngle and $.Blocks[*].Confidence all diverging.
3. Inspect the emulator's Blocks[0] (PAGE): its BoundingBox equals the following block's box rather than spanning the detected page content, and its Polygon corner order differs from the recorded one. Multiply Left/Top/Width/Height by the submitted page's pixel dimensions and confirm the rectangle does not enclose the content it claims to describe; repeat for a WORD/LINE block.
4. Note that the same constants (0.0355…, 0.1733…, 0.2733…) recur across unrelated blocks — the character-grid fallback in layout_page (services/service-com-amazonaws-textract-textract/src/state.rs:2237, fallbacks at :2275 and :2346) is answering instead of the measured regions.
5. Replay the same step twice and compare $.Blocks[1].Confidence between runs: it changes, confirming it is generated rather than measured.
6. After the fix, re-replay textract-sync-text-detection-and-document-analysis#task#1 (Issue-Trace/Issue-Step) and require it to pass.
