Issue-Source: trace-sweep-divergence
Issue-Trace: rekognition-start-text-detection-filter-validation
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rekognition-start-text-detection-filter-validation
Issue-Shape-Id: com.amazonaws.rekognition#RekognitionService
Issue-Key: rekognition|StartTextDetection|4xx->4xx|$.Code
Issue-Key: rekognition|StartTextDetection|4xx->4xx|$.Message
Issue-Key: rekognition|StartTextDetection|4xx->4xx|$.__type
Issue-Commit: a070d4380c02f514f4a51a90ba0c01e0e2657f3b

# Rekognition StartTextDetection accepts a Polygon region of interest and refuses on S3 instead of InvalidParameterException

> _Note: this issue was identified against the code base at commit `a070d4380c02f514f4a51a90ba0c01e0e2657f3b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartTextDetection

## Description
Cause 1 of 1: StartTextDetection does not reject a Filters.RegionsOfInterest entry that carries a Polygon, and refuses the request for an unrelated reason instead.

AWS: Smithy model services/service-com-amazonaws-rekognition-rekognitionservice/smithy-model/com-amazonaws-rekognition-rekognitionservice.json - StartTextDetection takes Filters: StartTextDetectionFilters, whose RegionsOfInterest is a list (@length min 0, max 10) of RegionOfInterest; RegionOfInterest models both a BoundingBox member and a Polygon member ("It uses a BoundingBox or Polygon to set a region of the screen"), so a Polygon is structurally valid in the shape and must be rejected by the operation's own validation. StartTextDetection models InvalidParameterException (errorKind client, httpError 400, members Message/Code/Logref). The recorded responses show AWS refusing a polygon region of interest for this operation with HTTP 400, __type/Code 'InvalidParameterException' and the message 'The StartTextDetection API does not support polygons as a region of interest, only rectangles are currently supported'. That message is entirely fixed text for this error class - it names the API (StartTextDetection) and has no variable parts taken from the request or state. The API-name portion is the only template slot and it is fixed per operation.

Emulator: for the same request the emulator answers HTTP 400 but with __type/Code 'InvalidS3ObjectException' and the message 'Unable to get object metadata from S3. Check object key, region and/or access permissions.' - i.e. it never inspects the region-of-interest filter at all and fails the request on the Video S3Object lookup first, so the polygon input is silently treated as acceptable and an unrelated error class is surfaced. Both steps of the cluster (task#3 and task#4) diverge the same way.

Why: a client that relies on AWS's behavior cannot distinguish a malformed filter from a missing/inaccessible S3 object. Code branching on the error class retries or re-resolves S3 credentials/keys (InvalidS3ObjectException is an access/location problem) for what is actually an unfixable request-shape problem, and SDK error handling that catches InvalidParameterException to surface a user-facing "polygons are not supported" message never fires. It also means a polygon filter passed to an otherwise-valid video would be accepted rather than refused, so the emulator admits jobs AWS rejects.

Fix: StartTextDetection's input validation in the rekognition service crate - the filter validation must run before the Video/S3Object resolution step, reject any Filters.RegionsOfInterest member that carries a Polygon with InvalidParameterException (HTTP 400, Code/__type 'InvalidParameterException') and the fixed message above, and only then resolve the S3 object. Note the existing open issue 20261128T154758Z-rekognition-request-validation-emits-wrong-error-class-and.md covers wrong error class/constraint-message text for blank, list-member and pattern-constrained inputs; it does not own this cluster or this polygon rule.

Traces: rekognition-start-text-detection-filter-validation#task#3 (representative) and rekognition-start-text-detection-filter-validation#task#4.

## Evidence
Fixture rekognition-start-text-detection-filter-validation, step task#3 (and task#4), operation StartTextDetection.
Expected (recorded AWS): HTTP 400; $.__type = 'InvalidParameterException'; $.Code = 'InvalidParameterException'; $.Message = 'The StartTextDetection API does not support polygons as a region of interest, only rectangles are currently supported'.
Actual (emulator): HTTP 400; $.__type = 'InvalidS3ObjectException'; $.Code = 'InvalidS3ObjectException'; $.Message = 'Unable to get object metadata from S3. Check object key, region and/or access permissions.'
Status matches (400 vs 400); the error code and the error message both diverge. Fixed text of the required message: the whole sentence, with 'StartTextDetection' as the operation name; no request- or state-derived values appear in it.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay fixture rekognition-start-text-detection-filter-validation.
2. At step task#3 (repeat at task#4) call StartTextDetection with a Video.S3Object and Filters.RegionsOfInterest containing an entry whose Polygon member is set (a list of Point objects) rather than a BoundingBox.
3. Observe the response is a 400 InvalidS3ObjectException ('Unable to get object metadata from S3. Check object key, region and/or access permissions.') instead of a 400 InvalidParameterException with message 'The StartTextDetection API does not support polygons as a region of interest, only rectangles are currently supported'.
