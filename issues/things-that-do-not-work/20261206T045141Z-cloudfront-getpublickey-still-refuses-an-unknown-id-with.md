Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront.op-contract-get-public-key-wrong-resource-type-id-rejected
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront.op-contract-get-public-key-wrong-resource-type-id-rejected|run#16|AssertionError|assert message == "The specified CloudFront public key does not exist.", (
Issue-Commit: 4d8224ec2757df2f1ea6d238f33d8e19d8baf9a5

# CloudFront GetPublicKey still refuses an unknown id with 'Id format is invalid' instead of AWS's NoSuchPublicKey not-found sentence

> _Note: this issue was identified against the code base at commit `4d8224ec2757df2f1ea6d238f33d8e19d8baf9a5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetPublicKey

## Description
REOPENS 20261116T042606Z-cloudfront-getpublickey-reports-an-absent-public-key-id.md: its fix left the call refused. That issue is marked fixed, but a behavioral replay shows GetPublicKey still answers a well-formed identifier that names no public key with the malformed-identifier sentence rather than the resource-not-found sentence. This is not a new defect; it is the same pre-lookup identifier-format refusal, now observed through an id form the earlier fix did not cover (a CloudFront key-group id, which is shaped differently from a public-key id such as K2JCJMDEHXQW5F).

One cause.

Cause 1 of 1: GetPublicKey (GET /2020-05-31/public-key/{Id}) given an identifier that belongs to another CloudFront resource type (a key-group id) returns the correct status and error code but the wrong message. Failing check: cloudfront.op-contract-get-public-key-wrong-resource-type-id-rejected.

AWS: 404 NoSuchPublicKey whose Error.Message is the fixed text 'The specified CloudFront public key does not exist.' Smithy (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json): GetPublicKey input is {Id: string, @httpLabel, @required} with NO @pattern and NO @length constraint; http {method GET, uri /2020-05-31/public-key/{Id}, code 200}; modelled errors AccessDenied (httpError 403) and NoSuchPublicKey (httpError 404), documented 'The specified public key doesn't exist.' Because the model places no format constraint on Id, AWS carries any identifier through to the public-key lookup and reports the resource ABSENT — CloudFront resource-id namespaces are not interchangeable across resource types, so a key-group id (GetKeyGroup, uri /2020-05-31/key-group/{Id}) resolves to no public key and is reported as not found, never as malformed. Message anatomy: this message is ENTIRELY FIXED text for its error class — it contains no id, name, value, limit, timestamp or request id taken from the request or from emulator state — so reproducing the sentence verbatim is the whole requirement (the model supplies the error shape and 404 status; the wording is per recorded behavior).

Emulator: the refusal carries Error.Code NoSuchPublicKey (correct) but Error.Message 'Id format is invalid'. An identifier-format predicate is still evaluated against the {Id} path label BEFORE the state lookup, so a request whose id does not match the emulator's assumed public-key id shape never reaches the public-key store and is reported as malformed input. The check's positive control in the same run (GetPublicKey on the id returned by CreatePublicKey) succeeds, so the operation is reachable; only the miss path is misworded.

Why: the two sentences are different, non-interchangeable client contracts. 'Id format is invalid' tells a caller its own identifier handling is broken — a non-retryable programming error. 'The specified CloudFront public key does not exist.' tells the caller the key is merely absent, so the correct response is to create it or re-resolve it. Any client or test that branches on the not-found wording takes the wrong branch on every GetPublicKey miss. The emulator's format predicate is also strictly narrower than AWS's (which has none per the model), so an id outside the assumed shape is never resolved against state at all, even when a key with that id exists.

Fix: GetPublicKey's request validation / handler for GET /2020-05-31/public-key/{Id} — remove the pre-lookup identifier-format rejection for a form the model does not constrain, and let any id that names no stored public key fall through to the NoSuchPublicKey 404 carrying the fixed not-found text. Apply it to every id form, not only the one shape recorded earlier; the same inversion was reported and closed once already on this route.

Traces: behavioral check cloudfront.op-contract-get-public-key-wrong-resource-type-id-rejected (CreatePublicKey + CreateKeyGroup, then GetPublicKey with the key-group id).

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout (669/709 passed, bootstrap_signal=false, emulator serving).

Failing check: [mismatch] cloudfront.op-contract-get-public-key-wrong-resource-type-id-rejected
  File "check_cloudfront_op_contract_get_public_key_wrong_resource_type_id_rejected.py", line 42, in run
    assert message == "The specified CloudFront public key does not exist."
  AssertionError: expected AWS's exact not-found message for a key-group id, got 'Id format is invalid'

Expected (AWS): HTTP 404, Error.Code NoSuchPublicKey, Error.Message 'The specified CloudFront public key does not exist.'
Actual (emulator): HTTP 404, Error.Code NoSuchPublicKey (matches), Error.Message 'Id format is invalid' (diverges).

Message anatomy: the expected text is fixed for its error class; no part of it is templated from the request or from state, so neither the key-group id used in the run nor any other recorded value belongs in it. The emulator's 'Id format is invalid' is also fixed text, but from the wrong error class (malformed-input refusal instead of resource-absent refusal).

Smithy evidence: GetPublicKey — Id @httpLabel @required string with no pattern/length; output {PublicKey @httpPayload, ETag @httpHeader}; errors AccessDenied 403, NoSuchPublicKey 404 ('The specified public key doesn't exist.'). GetKeyGroup is a separate route /2020-05-31/key-group/{Id} with its own NoSuchResource 404, confirming the two id namespaces are distinct resources, not a shared format.

Prior filing: 20261116T042606Z-cloudfront-getpublickey-reports-an-absent-public-key-id.md (status fixed) described this exact message inversion on this route from the wire corpus; the behavioral replay shows the refusal wording still diverges.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from this checkout.
2. Replay the behavioral suite simparity-behavioral-aws-v1, or run the single check cloudfront.op-contract-get-public-key-wrong-resource-type-id-rejected.
3. The check calls CreatePublicKey (an RSA public key PEM) and keeps the returned PublicKey.Id, then CreateKeyGroup over that key and keeps the returned KeyGroup.Id.
4. Positive control: GetPublicKey(Id=<public key id>) succeeds and echoes its own Id.
5. Call GetPublicKey(Id=<key group id>) — i.e. GET /2020-05-31/public-key/<key-group id>.
6. Observe 404 with Error.Code NoSuchPublicKey and Error.Message 'Id format is invalid'. Expected 404 with Error.Code NoSuchPublicKey and Error.Message 'The specified CloudFront public key does not exist.' (status and code already match — compare only the message).
7. Re-replay cloudfront.op-contract-get-public-key-wrong-resource-type-id-rejected to confirm the cause is closed before submitting.
