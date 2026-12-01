Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch.rpcv2cbor-protocol-discriminator-and-framing-refusals
Issue-Shape-Id: com.amazonaws.cloudwatch#GraniteServiceVersion20100801
Issue-Key: cloudwatch.rpcv2cbor-protocol-discriminator-and-framing-refusals|_coral_code#61|AssertionError|assert isinstance(etype, str) and etype.startswith(_CORAL), (
Issue-Commit: c3ae848f816016b68d87df1950eff149b7c9a0b2

# cloudwatch: over rpc-v2-cbor a failed SigV4 signature is answered with a bare __type 'SignatureDoesNotMatch' instead of the coral-namespaced com.amazon.coral.service#InvalidSignatureException

> _Note: this issue was identified against the code base at commit `c3ae848f816016b68d87df1950eff149b7c9a0b2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutMetricData

## Description
One net-new root cause, grounded in a failing behavioral check under the suite heading `cloudwatch`.

Cause 1 of 1: the auth refusal served on the smithy-rpc-v2-cbor route does not carry a coral-namespaced error discriminator, so a client cannot tell an authentication failure from a framing or a validation failure.

AWS: Smithy: service GraniteServiceVersion20100801 binds the protocols awsJson1_0, awsQuery and rpcv2Cbor (protocol_modifiers: awsQueryCompatible), authSchemes [sigv4] with sigv4Name `monitoring`. Authentication errors are framework errors and are not modeled on the operation, so recorded behavior only for the body: a POST to /service/GraniteServiceVersion20100801/operation/PutMetricData with `smithy-protocol: rpc-v2-cbor` whose SigV4 Authorization signature does not verify is refused with HTTP 403 and a CBOR error map whose `__type` is the coral SERVICE-namespaced name `com.amazon.coral.service#InvalidSignatureException`, alongside AWS's fixed sigv4 message text `The request signature we calculated does not match the signature you provided. Check your AWS Secret Access Key and signing method.` The requirement here is the namespace plus shape name: on this route CloudWatch classifies refusals into distinct coral names — `com.amazon.coral.service#UnknownOperationException` (unknown operation / wrong smithy service name in the path), `com.amazon.coral.service#SerializationException` (unparseable frame, JSON body on the CBOR route, empty body, type-mismatched member), `com.amazon.coral.service#MissingRequiredParameterException` (a decodable frame failing validation) and the auth name above. All of these are fixed text; nothing in this leg is request- or state-derived.

Emulator: the status is right (403) but the CBOR error map's `__type` is the bare string `SignatureDoesNotMatch` — the awsQuery/XML protocol's error code, with no namespace at all — so the body does not even yield a coral-namespaced name to compare. Every other leg of this check now passes, including the discriminator routing (404 + `<UnknownOperationException/>` off-route), the CBOR-encoded on-route 404s, the three SerializationException legs, the type-mismatched-member leg and both MissingRequiredParameterException message legs; only the auth leg diverges.

Why: an SDK on the rpc-v2-cbor route maps errors by the `__type` discriminator. An unnamespaced, Query-protocol code is not a name any CBOR client maps, so the refusal surfaces as an unknown/opaque error rather than an authentication failure; retry and credential-refresh classification (an auth failure is non-retryable and signals bad credentials, a serialization failure signals a bad frame) both diverge, and the one wire fact that separates "your signature is wrong" from "your bytes are wrong" is lost.

Fix: the cloudwatch crate's rpcv2Cbor error serialization path, and specifically the sigv4-verification rejection branch that short-circuits before protocol dispatch: an auth refusal on the CBOR route must be rendered through the same CBOR error serializer the other refusals use, with `__type` = `com.amazon.coral.service#InvalidSignatureException` and AWS's sigv4 message, instead of emitting the awsQuery error code. Related open issue 20261126T041316Z-cloudwatch-2-net-new-causes-the-pattern-validationexception.md carries an EARLIER leg of this same check (the type-mismatched CBOR member, which now passes); it does not carry this leg's replay key and the suite did not report this check as owned, so this cause is filed here.

Traces: cloudwatch.rpcv2cbor-protocol-discriminator-and-framing-refusals.

## Evidence
AssertionError from the check's leg 10 (tampered signature): `tampered SigV4 signature: error __type was 'SignatureDoesNotMatch', expected a 'com.amazon.coral.service#'-namespaced name`.

Request: POST <endpoint>/service/GraniteServiceVersion20100801/operation/PutMetricData, headers `smithy-protocol: rpc-v2-cbor`, `content-type: application/cbor`, `accept: application/cbor`, body = a well-formed definite-length CBOR PutMetricData frame, signed with SigV4 (signing name `monitoring`) and then the last 4 characters of the Authorization header replaced so the signature no longer verifies.

Expected: HTTP 403, CBOR error map with `__type` = `com.amazon.coral.service#InvalidSignatureException` (the check strips the `com.amazon.coral.service#` prefix and asserts the suffix is `InvalidSignatureException`).
Actual: HTTP 403 (correct) with `__type` = `SignatureDoesNotMatch` (no namespace).

The same check's preceding legs pass, which pins the divergence to the auth-refusal body alone.

## Steps to Reproduce
1. Build a well-formed definite-length CBOR body for PutMetricData, e.g. {"Namespace": "<a unique namespace>", "MetricData": [{"MetricName": "M", "Dimensions": [{"Name": "writer", "Value": "cbor"}], "Timestamp": <tag 1 epoch float>, "Value": 4.5, "Unit": "Count"}]}.
2. POST it to <endpoint>/service/GraniteServiceVersion20100801/operation/PutMetricData with headers `smithy-protocol: rpc-v2-cbor`, `content-type: application/cbor`, `accept: application/cbor`, signed with SigV4 using signing name `monitoring`.
3. Corrupt the signature: replace the final 4 characters of the computed `Authorization` header value, then send.
4. Decode the CBOR response body: the status is 403 but `__type` is `SignatureDoesNotMatch` instead of `com.amazon.coral.service#InvalidSignatureException`.
5. For contrast, send the same request with a garbage body (b"\xff\xff\xff\xff") and a valid signature: that refusal IS coral-namespaced (`com.amazon.coral.service#SerializationException`), showing only the auth branch bypasses the CBOR error serializer's namespacing.
