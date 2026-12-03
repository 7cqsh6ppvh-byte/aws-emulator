Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iot.device-certificate-shadow-update-over-https-merges-and-versions-the-named-shadow
Issue-Key: iot.device-certificate-shadow-update-over-https-merges-and-versions-the-named-shadow|run#24|AssertionError|assert status == 200, f"first shadow update answered {status}: {first!r}"
Issue-Commit: 09badd98601998079619fe12c3f3de49f931c9f7

# iot: the Device Shadow REST API on the published iot:Data-ATS address is unroutable — a certificate-authenticated POST/GET/DELETE /things/{thingName}/shadow answers 404 UnknownService

> _Note: this issue was identified against the code base at commit `09badd98601998079619fe12c3f3de49f931c9f7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateThingShadow

## Description
Cause 1 of 1: the emulator's front door does not dispatch the Device Shadow REST paths of the iot-data plane when the request carries no SigV4 credential scope, no X-Amz-Target and no recognisable Host header — which is exactly the shape of a device's mutual-TLS shadow call — so every certificate-authenticated shadow request is refused by the router before any iot-data handler is reached.

AWS: Smithy com.amazonaws.iotdataplane — UpdateThingShadow is POST /things/{thingName}/shadow with thingName as @httpLabel, shadowName as @httpQuery "name" and the state document as the @httpPayload, success code 200 carrying the merged shadow document as the payload; GetThingShadow is GET and DeleteThingShadow is DELETE on the same URI, both 200 with a JSON payload; ListNamedShadowsForThing is GET /api/things/shadow/ListNamedShadowsForThing/{thingName}. The modeled errors for these operations are UnauthorizedException (401), InvalidRequestException (400), MethodNotAllowedException (405), ResourceNotFoundException (404, Get/Delete), RequestEntityTooLargeException (413), UnsupportedDocumentEncodingException (415), ConflictException (409, Update), ThrottlingException (429), ServiceUnavailableException (503), InternalFailureException (500). Per the Device Shadow REST API reference (https://docs.aws.amazon.com/iot/latest/developerguide/device-shadow-rest-api.html) a device addresses these paths on the account's iot:Data-ATS endpoint over mutual TLS with its registered X.509 client certificate and NO SigV4 signature: the certificate is the principal and its attached IoT policy (iot:GetThingShadow / iot:UpdateThingShadow / iot:DeleteThingShadow on the thing's shadow ARN) decides the call. Required behavior on that path: an authorized update answers 200 with the merged document whose `version` advances by one per accepted update, whose `state` carries the merged desired/reported (and the server-computed `delta`), and whose `metadata` carries an integer epoch `timestamp` per leaf; a `null` leaf in the submitted state removes only that key and its metadata; a read after DeleteThingShadow answers HTTP 404 whose body has exactly the two keys {message, traceId} with message the fixed text `No shadow exists with name: '<shadowName>'` — the sentence and quoting are fixed, only <shadowName> comes from the request, and traceId is a per-request value and not part of the requirement.

Emulator: the first device-side call, POST /things/<thing>/shadow?name=settings over mutual TLS with the certificate minted by CreateKeysAndCertificate and a policy attached to its ARN, answers HTTP 404 with body {"__type":"UnknownService","message":"could not resolve a target service from the request (no SigV4 credential scope, X-Amz-Target, or Host header)"}. "UnknownService" is not a code in any IoT or iot-data model, and 404 here is not the modeled ResourceNotFoundException. Because the very first update is refused at the router, nothing downstream in this behavior is observable: version advancement (1, 2, 3), the merge of desired/reported with the computed delta, the integer metadata timestamps, null-key removal dropping the key's metadata, the signed GetThingShadow read agreeing with the device read, ListNamedShadowsForThing listing the one named shadow, and the post-delete 404 body shape are all unreached.

Why: a device doing exactly what the Device Shadow REST API prescribes — DescribeEndpoint(iot:Data-ATS), then an mTLS POST/GET/DELETE of /things/<thing>/shadow?name=<shadow> with its own certificate — gets a 404 with an error code that exists in no model instead of 200 or a modeled refusal. A client cannot distinguish "not authorized", "no such shadow" and "no such service"; the whole certificate-principal shadow data plane is unreachable, and any authorization or shadow-merge test that runs through it passes vacuously.

Fix: the front door's service resolution plus the iot-data shadow handlers' authentication — the router must dispatch the modeled iot-data shadow URIs (POST/GET/DELETE /things/{thingName}/shadow and GET /api/things/shadow/ListNamedShadowsForThing/{thingName}) by path/listener when no SigV4 scope, X-Amz-Target or matching Host is present, and the shadow handlers must authenticate the TLS client certificate as the IoT certificate principal, evaluate its attached IoT policies, and then serve the modeled 200 document (or the modeled 401/404/409/413 refusal) rather than letting the router answer UnknownService.

Related but NOT covering this: open issue 20261110T222008Z-iot-the-published-data-plane-address-serves-no.md describes the same router gap for the publish path POST /topics/{topic} and the /connections/* family and for DescribeEndpoint's address form; it names neither the /things/{thingName}/shadow family nor this check's replay key. Open issue 20261128T002112Z-iot-data-updatethingshadow-mishandles-null-attribute-removal-metadata.md concerns the SigV4-routed UpdateThingShadow handler's merge semantics, not the unroutable certificate-authenticated REST path.

Traces: iot.device-certificate-shadow-update-over-https-merges-and-versions-the-named-shadow.

## Evidence
Check iot.device-certificate-shadow-update-over-https-merges-and-versions-the-named-shadow.

Expected (AWS): the device's first mTLS POST /things/<thing>/shadow?name=settings with body {"state":{"desired":{"mode":"eco","fan":3}}} -> HTTP 200, payload {"state":{"desired":{"mode":"eco","fan":3}}, "version":1, ...}; a second update with {"state":{"reported":{"mode":"boost"}},"version":1} -> 200 version 2; a third with {"state":{"desired":{"fan":null}}} -> 200 version 3; the device's GET -> 200 version 3 with state {"desired":{"mode":"eco"},"reported":{"mode":"boost"},"delta":{"mode":"eco"}}, metadata.desired.mode.timestamp an integer > 0 and no metadata for the removed `fan`; the signed GetThingShadow read agreeing; ListNamedShadowsForThing -> ["settings"]; DELETE -> 200; a GET after the delete -> HTTP 404 with body keys exactly [message, traceId] and message the fixed sentence "No shadow exists with name: '<shadowName>'".

Actual (emulator): AssertionError at the first assertion — `assert status == 200, f"first shadow update answered {status}: {first!r}"` ->
  first shadow update answered 404: {'__type': 'UnknownService', 'message': 'could not resolve a target service from the request (no SigV4 credential scope, X-Amz-Target, or Host header)'}

Fixed text of the divergence: the status 404, the error code "UnknownService" and the quoted router message — none of which is modeled for UpdateThingShadow. The thing name, shadow name, certificate id and the host/port of the published endpoint in the diagnostics are per-run values and are not part of the requirement.

## Steps to Reproduce
1. Boot the emulator. Call iot CreateThing(thingName=<thing>) and DescribeThing to get <thingArn>.
2. Call iot CreatePolicy with {"Version":"2012-10-17","Statement":[{"Effect":"Allow","Action":["iot:GetThingShadow","iot:UpdateThingShadow","iot:DeleteThingShadow"],"Resource":["<thingArn>/settings"]}]}.
3. Call iot CreateKeysAndCertificate(setAsActive=true), save certificatePem and keyPair.PrivateKey to files, and AttachPolicy the policy to the certificate ARN.
4. Call iot DescribeEndpoint(endpointType='iot:Data-ATS') and take endpointAddress.
5. Over TLS to that address (port 8443) present the certificate and key as the client certificate, with NO SigV4 signature, and send POST /things/<thing>/shadow?name=settings with body {"state":{"desired":{"mode":"eco","fan":3}}}.
6. Observe HTTP 404 {"__type":"UnknownService","message":"could not resolve a target service from the request (no SigV4 credential scope, X-Amz-Target, or Host header)"} instead of 200 with the merged document at version 1. The same 404 is returned for GET and DELETE on that URI.
7. Replay iot.device-certificate-shadow-update-over-https-merges-and-versions-the-named-shadow.
