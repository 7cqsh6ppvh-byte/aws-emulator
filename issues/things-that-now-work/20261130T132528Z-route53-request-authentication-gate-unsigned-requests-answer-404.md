Issue-Source: trace-sweep-divergence
Issue-Trace: route53-unsigned-presigned-and-iso-8859-1-header-requests-to-a-hosted-zone
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: route53-unsigned-presigned-and-iso-8859-1-header-requests-to-a-hosted-zone
Issue-Shape-Id: com.amazonaws.route53#AWSDnsV20130401
Issue-Key: route53|GetHostedZone|4xx->4xx|$.ErrorResponse
Issue-Key: route53|GetHostedZone|4xx->4xx|$headers.content-type
Issue-Key: route53|GetHostedZone|4xx->4xx|status
Issue-Key: route53|ListResourceRecordSets|4xx->4xx|$.ErrorResponse
Issue-Key: route53|ListResourceRecordSets|4xx->4xx|$headers.content-type
Issue-Key: route53|ListResourceRecordSets|4xx->4xx|status
Issue-Key: route53|GetHostedZone|2xx->4xx|$.GetHostedZoneResponse
Issue-Key: route53|GetHostedZone|2xx->4xx|status
Issue-Commit: a4a43a946776924415a687a22e146cc7f3b29056

# route53 request authentication gate: unsigned requests answer 404 JSON instead of the 403 MissingAuthenticationToken XML envelope, and a request AWS serves is refused 403

> _Note: this issue was identified against the code base at commit `a4a43a946776924415a687a22e146cc7f3b29056`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetHostedZone

## Description
THREE net-new causes, one shared fault: the emulator's front-door authentication/routing gate for the Route 53 REST-XML endpoint does not decide a request's identity the way AWS does. A request with NO SigV4 credentials is not recognised as a Route 53 request at all (it is answered 404 with a JSON body instead of Route 53's 403 MissingAuthenticationToken XML refusal), and a request the recording shows AWS authenticating and serving is refused 403. Both halves are the same gate seen from the two sides, which is why they are bundled; each cause must be closed on its own fixture step.

Cause 1 of 3: an UNSIGNED GetHostedZone is answered 404 with a JSON body instead of 403 MissingAuthenticationToken. Fixture route53-unsigned-presigned-and-iso-8859-1-header-requests-to-a-hosted-zone, step task#2 (cluster also covers #task#3).
AWS: GET /2013-04-01/hostedzone/{Id} with no Authorization header and no SigV4 query credentials is refused 403 with Content-Type text/xml and Route 53's REST-XML error envelope: ErrorResponse{Error{Type 'Sender', Code 'MissingAuthenticationToken', Message 'Request is missing Authentication Token'}, RequestId}. Every part of that message is FIXED text — the error class has no request- or state-derived variable part; only RequestId varies per run (the recording shapes it rather than asserting it). Smithy (services/service-com-amazonaws-route53-awsdnsv20130401/smithy-model/com-amazonaws-route53-awsdnsv20130401.json): GetHostedZone models only InvalidInput (400) and NoSuchHostedZone (404); MissingAuthenticationToken is not a modelled shape in this service's model, so the status, code, Type and message text are recorded behavior only — the recording is the authority. What the model does fix is the envelope family: the service's protocol is REST-XML, so an error body is XML (text/xml), never JSON.
Emulator: answers 404 with Content-Type application/x-amz-json-1.1 and no ErrorResponse element at all. Hypothesis: the front door resolves a request to a service from its SigV4 credential scope, so a request carrying no Authorization header is attributed to no service and falls through to the router's generic JSON not-found, instead of being attributed to route53 by its /2013-04-01/ URI path and refused by route53's own XML error channel.
Why: anonymous or credential-less callers (a misconfigured SDK client, an expired credential chain, a browser or curl probe) get a 404 saying the resource does not exist, so a client concludes the hosted zone is gone and may recreate it, instead of reading the 403 MissingAuthenticationToken that tells it to supply credentials. The JSON content type also breaks every SDK's error parser for this service: an XML-protocol client cannot parse the body at all and surfaces an unmodelled transport error rather than the error code.
Fix: the front door's service-attribution and error-envelope path (the router/auth middleware that decides which service a request belongs to and which error channel answers it) — a request on the Route 53 REST-XML endpoint must be attributed to route53 from its URI before credentials are examined, and a credential-less request must be refused 403 in Route 53's text/xml ErrorResponse envelope with Type Sender and Code MissingAuthenticationToken.

Cause 2 of 3: the same unsigned-request refusal is wrong for ListResourceRecordSets, so this is the endpoint's behaviour and not one operation's. Fixture route53-unsigned-presigned-and-iso-8859-1-header-requests-to-a-hosted-zone, step task#4.
AWS: GET /2013-04-01/hostedzone/{HostedZoneId}/rrset with no credentials is refused 403, Content-Type text/xml, body ErrorResponse{Error{Type 'Sender', Code 'MissingAuthenticationToken', Message 'Request is missing Authentication Token'}, RequestId} — the identical fixed-text refusal; the operation and the hosted zone addressed do not change it. Smithy: ListResourceRecordSets models InvalidInput (400) and NoSuchHostedZone (404) only; the refusal is recorded behavior only, as in Cause 1.
Emulator: answers 404 with Content-Type application/x-amz-json-1.1 and no ErrorResponse body.
Why: same as Cause 1, on the read path a client uses to enumerate a zone's records — a credential problem is reported as a missing resource, and the body cannot be parsed by an XML-protocol SDK. It is listed separately because it is a separate replayed step that a fix must be confirmed against: a path-based attribution fix applied only to the hosted-zone read URI would leave the /rrset sub-resource behind.
Fix: the same front-door attribution/error-envelope path, applied to the whole /2013-04-01/ URI space rather than per operation.

Cause 3 of 3: a GetHostedZone the recording shows AWS AUTHENTICATING and serving is refused 403. Fixture route53-unsigned-presigned-and-iso-8859-1-header-requests-to-a-hosted-zone, step task#8.
AWS: this step's request — the fixture's non-plain-Authorization variant (a SigV4 query-string/presigned request, or a request whose headers carry ISO-8859-1-encoded bytes) — is accepted and answered 200 with the full GetHostedZoneResponse for the zone: HostedZone{Config{PrivateZone false, HostedZoneTier STANDARD}, ResourceRecordSetCount 2, Features{...}}, DelegationSet{NameServers}, HostedZoneDeletionProtectionEnabled 'false'. AWS authenticates SigV4 presented in the query string exactly as it does in the Authorization header, and a header value that is not ASCII is canonicalised, not rejected. Smithy: GetHostedZone is a GET with sigv4 auth and models no authentication error at all (InvalidInput 400, NoSuchHostedZone 404), so 200-for-a-valid-signature is recorded behavior only; the recording is the authority that this request is a validly authenticated one.
Emulator: answers 403 with no GetHostedZoneResponse body. Hypothesis: the gate accepts only an Authorization-header signature and rejects a query-string (presigned) one outright, or it recomputes the canonical request over non-ASCII header bytes differently from AWS so the signature comparison fails. The two neighbouring steps of the same fixture that DO pass (#task#9, #task#10) show the gate serving the sibling variant, so the defect is specific to the credential presentation this step uses.
Why: a client that reaches Route 53 through a presigned URL or sends any header whose value is not pure ASCII is locked out of a zone it is entitled to read — a legitimate request is refused as unauthenticated, which is strictly worse than a wrong error body: the call cannot be made at all, and no retry or credential refresh fixes it.
Fix: the SigV4 verification path in the front door (the signature-presentation handling that chooses between header and query-string credentials, and the canonical-request construction for header values) — accept a valid query-string SigV4 presentation and canonicalise non-ASCII header bytes the way AWS does, so a validly signed request reaches the GetHostedZone handler.

Traces: route53-unsigned-presigned-and-iso-8859-1-header-requests-to-a-hosted-zone#task#2 (Cause 1, also #task#3), #task#4 (Cause 2), #task#8 (Cause 3). The RequestId in the recorded error bodies and the zone id / name-server hostnames in the recorded success body are per-run values and are not part of any requirement.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the booted emulator (54 fixtures, 384 steps, 370 passed, 14 mismatched, score 96.4%). Three mismatch clusters, all in fixture route53-unsigned-presigned-and-iso-8859-1-header-requests-to-a-hosted-zone:

Cluster 1 — GetHostedZone, #task#2 (also #task#3), expected 403 / actual 404:
  status: expected 403, got 404
  $.ErrorResponse: missing (expected {'Error': {'Type': 'Sender', 'Code': 'MissingAuthenticationToken', 'Message': 'Request is missing Authentication Token'}, 'RequestId': '<shaped-not-asserted>'}, got None)
  $headers.content-type: value_mismatch (expected 'text/xml', got 'application/x-amz-json-1.1')

Cluster 2 — ListResourceRecordSets, #task#4, expected 403 / actual 404:
  status: expected 403, got 404
  $.ErrorResponse: missing (expected {'Error': {'Type': 'Sender', 'Code': 'MissingAuthenticationToken', 'Message': 'Request is missing Authentication Token'}, 'RequestId': '<shaped-not-asserted>'}, got None)
  $headers.content-type: value_mismatch (expected 'text/xml', got 'application/x-amz-json-1.1')

Cluster 3 — GetHostedZone, #task#8, expected 200 / actual 403:
  status: expected 200, got 403
  $.GetHostedZoneResponse: missing (expected {'HostedZone': {'Id': '/hostedzone/<zone-id>', 'Name': '<generated>.sim2real-probe.com.', 'CallerReference': '<generated>', 'Config': {'PrivateZone': 'false', 'HostedZoneTier': 'STANDARD'}, 'ResourceRecordSetCount': '2', 'Features': {'AcceleratedRecoveryStatus': 'DISABLED', 'ChangeHistory': {'Status': 'DISABLED'}, 'ChangeGuardrails': {'ChangeGuardrail': [NS_OCCLUSION_CHECK DISABLED, NS_DELEGATION_AUTHORITY_CHECK ENABLED, NS_FORMAT_CHECK ENABLED, ALIAS_TARGET_CHECK DISABLED, ACTIVE_RECORD_CHECK DISABLED, ACTIVE_DELEGATION_CHECK DISABLED]}}}, 'DelegationSet': {'NameServers': {'NameServer': [4 x '<shaped-not-asserted>']}}, 'HostedZoneDeletionProtectionEnabled': 'false'}, got None)

Steps #task#5, #task#9 and #task#10 of the same fixture ARE served 200 by the emulator (they diverge only in body members, filed separately), so the endpoint does serve signed requests for this zone — clusters 1/2 are the credential-less path and cluster 3 is the alternative credential presentation.

Model evidence: smithy_query(query="operation", operation="GetHostedZone,ListResourceRecordSets") on services/service-com-amazonaws-route53-awsdnsv20130401/smithy-model/com-amazonaws-route53-awsdnsv20130401.json — GetHostedZone GET /2013-04-01/hostedzone/{Id}, success 200, errors InvalidInput (400) and NoSuchHostedZone (404); ListResourceRecordSets GET /2013-04-01/hostedzone/{HostedZoneId}/rrset, success 200, same two errors. The service is REST-XML, so error bodies are text/xml ErrorResponse envelopes; smithy_query(query="shape", shape="MissingAuthenticationToken") reports the shape is not in the model, so the 403 refusal's code/Type/message are recorded behavior only.

No open issue covers this: the corpus's other unsigned/presigned envelope findings are filed against other services (20261127T205235Z-ec2-unsigned-and-presigned-query-requests-answer-a.md, 20261128T154320Z-sns-request-envelope-handling-refuses-origin-bearing-unsigned.md, 20261129T083755Z-s3-sigv4-verification-gaps-unsigned-x-amz-headers.md, 20261130T011247Z-lambda-http-header-handling-refuses-signed-origin-requests.md) and none of them names the route53 endpoint or these fixture steps.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.
2. Cause 1: replay fixture route53-unsigned-presigned-and-iso-8859-1-header-requests-to-a-hosted-zone step task#2 (and task#3) — GET /2013-04-01/hostedzone/{Id} with NO Authorization header and no SigV4 query parameters. AWS: 403, Content-Type text/xml, body ErrorResponse with Error.Type 'Sender', Error.Code 'MissingAuthenticationToken', Error.Message 'Request is missing Authentication Token'. Emulator: 404 with Content-Type application/x-amz-json-1.1 and no ErrorResponse.
3. Cause 2: replay step task#4 of the same fixture — GET /2013-04-01/hostedzone/{HostedZoneId}/rrset with no credentials — and check the same three things (status 403, text/xml, the identical ErrorResponse body).
4. Cause 3: replay step task#8 of the same fixture — the request variant that presents its SigV4 credentials other than in a plain ASCII Authorization header (query-string/presigned, or a request carrying ISO-8859-1 header bytes). AWS: 200 with the full GetHostedZoneResponse for the zone. Emulator: 403 with no response body. Compare against steps task#5/task#9/task#10 of the same fixture, which the emulator does serve, to isolate which credential presentation the gate rejects.
5. All three steps must replay with the recorded status, content type and body before this issue is closed.

## Resolution, and what is NOT fixed

FIXED — causes 1 and 2, the credential-less half of the gate, on the rule that a REST
endpoint attributes a request to its service from the request's own method and URI before
anything about a credential is read, and then answers a caller its authentication layer
refused in ITS OWN error envelope with the class AWS's SigV4 front door names for that
failure:

* `src/service.rs::can_handle` claims a request that names no service at all when this
  model binds a route for its method and URI — the shared rule
  `service_common::anonymous_route_claim::claims_unattributed_modeled_route`, read off the
  generated routing table the router itself dispatches through (`src/service/endpoint_claim.rs`
  carries why this endpoint takes that form). Claiming opens no surface: the router still
  authenticates the request it selected, so what changes is which envelope answers it.
* `src/service/authentication_refusal.rs` names the three codes this endpoint answers the
  authentication failures with (`MissingAuthenticationToken`, `InvalidClientTokenId`,
  `SignatureDoesNotMatch`), handed to the shared
  `service_common::authentication_refusal::AuthenticationRefusalDefinition`, which owns the
  rule and AWS's fixed sentence for each class; `src/service/envelope.rs` renders it in this
  service's `<ErrorResponse>` with the envelope's `RequestId`, announced under the media type
  Route 53 answers XML under (`text/xml`, through
  `service_common::response_media_type::ResponseMediaType`).
* Driven over a table in `tests/all/front_door_authentication.rs` with request authentication
  ON: a zone read, its `rrset` sub-resource, two collection reads, another resource family and
  a create, on this service's endpoint host and on the emulator's own address, against what
  the request presented (nothing, another `Authorization` scheme, a key never issued, the
  account's key under the wrong secret, and the account's own credential in both SigV4
  presentations, which are served).

Wire keys `route53|ListResourceRecordSets|4xx->4xx|{status,$headers.content-type,$.ErrorResponse}`
replay clean; the three `route53|GetHostedZone|4xx->4xx|...` keys no longer fail and the unit
now diverges later, on `$.GetHostedZoneResponse.HostedZone.Features.*`, which is
20261130T132528Z-route53-gethostedzone-response-projection-diverges-deletion-protection-member.md
(its cause 3 names steps task#5/#9/#10 of this very fixture) and not this issue's. The media
type is announced on EVERY XML document this service answers, success documents included,
because that is this service's wire for all of them rather than a property of the error
envelope; no success-path content-type key moved in the replay.

NOT FIXED — cause 3 (step task#8, the ISO-8859-1-header variant), left exactly as it was and
blocked by the read-only core. `vendor/server/src/request_authentication.rs::header_values`
(lines 388-391, `values.filter_map(move |value| Some((name, value.to_str().ok()?)))`) DROPS
from the canonical request every header named in the request's `SignedHeaders` whose value
`http::HeaderValue::to_str` will not yield — and `to_str` yields a `&str` only for visible
ASCII — while the client signed that header and listed it, so the verifier's canonical request
and its `SignedHeaders` differ from the client's and no request signing a non-ASCII header
value can verify. Measured on this checkout with authentication on: the same signed
`GET /2013-04-01/hostedzone/{Id}` is served with an ASCII-valued extra signed header and
refused 403 `SignatureDoesNotMatch` when that header's value is `café`, both as UTF-8 and as
ISO-8859-1 octets. No seam under `services/` can reach it: the router authenticates the
request's parts as received between selecting the service and running the operation,
`can_handle` and `override_operation` only READ the request, and the authenticator is
registered by `MultiServiceRouter::new()` in the same read-only tree. Closing it needs that
core function to present every signed header to the signer with the octets the client signed
(HTTP header values are ISO-8859-1 octets) instead of dropping the header when `to_str` fails.
The wire keys `route53|GetHostedZone|2xx->4xx|{status,$.GetHostedZoneResponse}` therefore
remain open.
