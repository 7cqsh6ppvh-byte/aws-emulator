Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb__lambda__rekognition__s3.detect-labels-on-an-s3-object-narrows-by-maxlabels-and-minconfidence
Issue-Key: dynamodb__lambda__rekognition__s3.detect-labels-on-an-s3-object-narrows-by-maxlabels-and-minconfidence|run#8|AssertionError|assert len(labels) >= 2, (
Issue-Commit: c40a4c08d281528f5647c12fa3f7e5ef1aae1a1f

# dynamodb__lambda__rekognition__s3: DetectLabels on an S3 object yields a single degenerate label, so MaxLabels/MinConfidence narrowing is unobservable

> _Note: this issue was identified against the code base at commit `c40a4c08d281528f5647c12fa3f7e5ef1aae1a1f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DetectLabels

## Description
=== Cause 1 of 1: DetectLabels returns one label for an ordinary JPEG ===
AWS: DetectLabels reading an image by reference (Image={'S3Object': {'Bucket': ..., 'Name': ...}}) answers with a Labels list of several labels for an ordinary photographic/solid-colour JPEG, each with a Confidence, plus a LabelModelVersion (Smithy: DetectLabels input MaxLabels (UInteger, min 0) and MinConfidence (Percent, 0..100); output Labels, LabelModelVersion). MaxLabels is a hard cap and MinConfidence a monotone filter over the SAME scores, so the MaxLabels=1 answer is the highest-confidence label of the wider answer and raising MinConfidence only removes labels. Recorded behavior only for the exact label set: the recording shows at least two labels clearing MinConfidence 70 for the seeded 64x64 solid RGB JPEG, which is what makes the cap-and-filter relations observable at all. The particular names/confidences are per-run model output and are not the requirement — the requirement is that a valid image yields more than one scored label so MaxLabels and MinConfidence have something to narrow.
Emulator: DetectLabels on the seeded JPEG stored in S3 returns exactly ONE label, [('Monochrome', 100.0)] — a single degenerate label at confidence 100.0. With one label, MaxLabels=1 trivially equals the whole answer and MinConfidence can never remove anything, so every narrowing relation the operation guarantees holds only vacuously.
Why: a client that uses DetectLabels to rank or page labels (take the top N, drop everything under a confidence floor, compare two thresholds) gets a one-element answer that never exercises its ranking or filtering, and any label-driven branch (store the top-k labels in DynamoDB, route on a detected label) sees a single hard-coded-looking label instead of a scored set. Confidence 100.0 on a single label also tells the caller the detector is certain, which the real service does not claim.
Fix: the Rekognition DetectLabels handler's label-production path (the component that derives Labels/Confidence from the decoded image bytes, including the S3Object read path) — it must produce a plural scored label set for a valid image so MaxLabels can cap it and MinConfidence can filter it; the MaxLabels/MinConfidence application itself must then be a cap and a filter over those same scores.
Traces: dynamodb__lambda__rekognition__s3.detect-labels-on-an-s3-object-narrows-by-maxlabels-and-minconfidence

## Evidence
Expected: DetectLabels(Image={'S3Object': {...}}, MaxLabels=10, MinConfidence=70) returns >= 2 labels (so that MaxLabels=1 selects the top one and MinConfidence=95 can only remove labels), each with Confidence >= 70, plus a non-empty LabelModelVersion.
Actual (replay): AssertionError — 'the seeded image must yield at least two labels at MinConfidence 70 for the narrowing relations to be observable; DetectLabels returned [('Monochrome', 100.0)]'. The emulator served one label at confidence 100.0; the check stopped there, so the MaxLabels cap, the LabelModelVersion agreement and the MinConfidence monotonicity assertions were never reached.

## Steps to Reproduce
1. Create an S3 bucket (LocationConstraint = region except us-east-1).
2. PutObject a small valid JPEG as alpha.jpg with ContentType image/jpeg (the check uses a 64x64 solid RGB(200,30,30) JPEG at quality 90, carried base64 in the check source).
3. Call rekognition DetectLabels with Image={'S3Object': {'Bucket': <bucket>, 'Name': 'alpha.jpg'}}, MaxLabels=10, MinConfidence=70 and count the returned Labels.
4. Repeat with MaxLabels=1 and with MinConfidence=95 and compare the sets.
Re-replay: dynamodb__lambda__rekognition__s3.detect-labels-on-an-s3-object-narrows-by-maxlabels-and-minconfidence
