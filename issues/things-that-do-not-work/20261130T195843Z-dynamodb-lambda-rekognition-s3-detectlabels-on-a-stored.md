Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb__lambda__rekognition__s3.detect-labels-on-an-s3-object-narrows-by-maxlabels-and-minconfidence
Issue-Key: dynamodb__lambda__rekognition__s3.detect-labels-on-an-s3-object-narrows-by-maxlabels-and-minconfidence|run#8|AssertionError|assert len(labels) >= 2, (
Issue-Commit: 1f60444ea2054abf0b059236db9be52c89080c5e

# dynamodb__lambda__rekognition__s3: DetectLabels on a stored S3 image returns a single synthetic label at Confidence 100, so MaxLabels/MinConfidence narrowing is unobservable

> _Note: this issue was identified against the code base at commit `1f60444ea2054abf0b059236db9be52c89080c5e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DetectLabels

## Description
Cause 1 of 1: Rekognition DetectLabels answers with one label for an image real Rekognition labels many ways, so the request's narrowing parameters have nothing to narrow.

AWS: DetectLabels run over an S3Object returns the labels its model detects for the image, each with a Confidence percentage, ordered by Confidence descending, filtered to Confidence >= MinConfidence and truncated to at most MaxLabels entries, together with a LabelModelVersion. Smithy: DetectLabels.MinConfidence targets Percent with @range min 0 max 100; MaxLabels targets UInteger with @range min 0; output members Labels (list) and LabelModelVersion. A photographic image returns several labels well above MinConfidence 70, which is what makes the two documented narrowing relations observable (lowering MaxLabels shortens the list; raising MinConfidence drops the low-confidence tail).

Emulator: for the seeded image DetectLabels returns exactly one entry, `[('Monochrome', 100.0)]`, at MinConfidence 70. The reply the emulator serves carries a single fixed label pinned at Confidence 100.0 regardless of the image content, so neither narrowing relation can be exercised.

Why: a client that branches on detected labels (the common "tag the uploaded image, write the labels to DynamoDB" pipeline) gets one label with perfect confidence for every image, so label-driven routing, thresholding on MinConfidence and paging/truncating with MaxLabels all behave differently than against AWS, and any test of those behaviours passes vacuously.

Fix: the DetectLabels handler's label inference for an S3Object image — it must produce a plausible multi-label result with varying confidences, and apply MinConfidence filtering and MaxLabels truncation over that result.

Traces: dynamodb__lambda__rekognition__s3.detect-labels-on-an-s3-object-narrows-by-maxlabels-and-minconfidence.

## Evidence
Expected (AWS): DetectLabels(Image={S3Object:{Bucket,Name}}, MinConfidence=70) returns two or more labels, so that a smaller MaxLabels returns a strict prefix of the list and a higher MinConfidence drops the lower-confidence entries.

Actual (emulator):

  AssertionError: the seeded image must yield at least two labels at MinConfidence 70 for the narrowing relations to be observable; DetectLabels returned [('Monochrome', 100.0)]

(check_dynamodb__lambda__rekognition__s3_detect_labels_on_an_s3_object_narrows_by_maxlabels_and_minconfidence.py line 51)

## Steps to Reproduce
1. Create an S3 bucket and put an image object into it.
2. rekognition.DetectLabels(Image={"S3Object":{"Bucket":<bucket>,"Name":<key>}}, MinConfidence=70) — AWS returns several labels with differing Confidence values; the emulator returns one label 'Monochrome' at Confidence 100.0.
3. Repeat with MaxLabels=1 and with a higher MinConfidence and compare the list lengths — against the emulator the result is unchanged, so neither narrowing relation holds.
