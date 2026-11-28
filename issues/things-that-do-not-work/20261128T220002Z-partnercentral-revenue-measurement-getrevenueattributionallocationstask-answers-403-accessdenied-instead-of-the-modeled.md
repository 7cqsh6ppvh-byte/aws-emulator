Issue-Source: trace-sweep-divergence
Issue-Trace: partnercentral-revenue-measurement-start-allocations-task-validation-refusals
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: partnercentral-revenue-measurement-start-allocations-task-validation-refusals
Issue-Shape-Id: com.amazonaws.partnercentralrevenuemeasurement#PartnerCentralRevenueMeasurement
Issue-Key: partnercentral-revenue-measurement|GetRevenueAttributionAllocationsTask|4xx->4xx|status
Issue-Related: 20261127T214602Z-partnercentral-revenue-measurement-every-rpcv2cbor-request-to-partnercentral-revenue-measurement-is.md
Issue-Commit: faf5407dc3bf90f3dea6af69327efcd619593a63

# GetRevenueAttributionAllocationsTask answers 403 AccessDenied instead of the modeled 404 ResourceNotFoundException

> _Note: this issue was identified against the code base at commit `faf5407dc3bf90f3dea6af69327efcd619593a63`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetRevenueAttributionAllocationsTask

## Description
ONE cause for the service `partnercentral-revenue-measurement`.

=== Cause 1 of 1: GetRevenueAttributionAllocationsTask for a well-formed but unknown revenue-attribution id must answer 404 ResourceNotFoundException; the emulator answers 403 AccessDenied for the signed request instead. ===

AWS: Smithy (services/service-com-amazonaws-partnercentralrevenuemeasurement-partnercentralrevenuemeasurement/smithy-model/com-amazonaws-partnercentralrevenuemeasurement-partnercentralrevenuemeasurement.json) — service PartnerCentralRevenueMeasurement, version 2022-07-26, protocols [rpcv2Cbor], sigv4Name `partnercentral`, endpointPrefix `partnercentral-prm` (the two differ; the SigV4 credential scope carries the sigv4Name). GetRevenueAttributionAllocationsTask is @readonly, input GetRevenueAttributionAllocationsTaskInput{Catalog (required, enum CatalogName), RevenueAttributionIdentifier (required, @length 16..1011, @pattern ^(arn:[a-z-]+:partnercentral:[a-z0-9-]+:[0-9]{12}:catalog/[a-zA-Z]+/revenue-attribution/ra-[a-z0-9]{13}|ra-[a-z0-9]{13})$)} and declares errors AccessDeniedException(403), InternalServerException(500), ResourceNotFoundException(404), ThrottlingException(429), ValidationException(400). ResourceNotFoundException: errorKind client, @httpError(404), members Message (required, String) and Reason (required, enum ResourceNotFoundExceptionReason whose only value is RESOURCE_NOT_FOUND). So a request that is correctly signed and names an id which satisfies the pattern but does not exist is a 404 ResourceNotFoundException, NOT an authorization failure.
Recorded behavior for the wire shape: HTTP 404, `__type` = `com.amazonaws.partnercentralrevenuemeasurement#ResourceNotFoundException`, `Reason` = `RESOURCE_NOT_FOUND`, `Message` = fixed text `Revenue attribution ` + the identifier taken verbatim from the request's RevenueAttributionIdentifier (unquoted) + ` doesn't exist. Verify the ID and try again.` — the identifier is the ONLY variable part of that message; everything else is fixed text. The body is CBOR (`application/cbor`), because rpcv2Cbor is this service's only protocol.

Emulator: HTTP 403 with body `{"__type": "AccessDenied", "message": "Sign the request with the emulator credentials"}` — the status is wrong (403 for 404), the error code is wrong and is not even a modeled shape of this service (`AccessDenied`, where the service models `AccessDeniedException` / `com.amazonaws.partnercentralrevenuemeasurement#AccessDeniedException` for a genuine denial), the error message is the emulator's own credential advice rather than AWS's not-found wording, and BOTH members the modeled exception marks required are absent: no `Message` and no `Reason`. The replay detail reports exactly: `status: expected 404, got 403`; `$.__type: value_mismatch (expected 'com.amazonaws.partnercentralrevenuemeasurement#ResourceNotFoundException', got 'AccessDenied')`; `$.Message: missing (expected "Revenue attribution <id> doesn't exist. Verify the ID and try again.", got None)`; `$.Reason: missing (expected 'RESOURCE_NOT_FOUND', got None)`. The same 403/`AccessDenied` refusal is returned for every step of all three fixtures in this corpus (18/18 mismatched, score 0%), i.e. the request is rejected before the operation handler ever runs even though the fixture presents SigV4-signed requests the emulator is expected to accept.

Why: a client branching on ResourceNotFoundException to decide "this revenue attribution has no allocations task" instead receives a 403 whose code is unmodeled for this service. An SDK maps 403/AccessDenied to an authorization failure, so the caller retries with different credentials or aborts as unauthorized instead of handling a missing resource; it cannot distinguish a genuine permission problem from a nonexistent id. Because the required `Message` and `Reason` members are absent, a generated client cannot deserialize the modeled exception at all, and the error carries no diagnosis of which id was not found.

Fix: the request-authorization/credential-acceptance layer in front of the rpcv2Cbor dispatch must accept the signed request and hand it to the service (and, when it does deny, it must deny in the service's own modeled shape and protocol — `AccessDeniedException` with required Message and Reason, serialized as CBOR, not a bare `AccessDenied`/`message` pair); then GetRevenueAttributionAllocationsTask's handler lookup must return the modeled ResourceNotFoundException (Message worded as above with the request's identifier substituted, Reason = RESOURCE_NOT_FOUND) and its error serializer must emit `__type` = `com.amazonaws.partnercentralrevenuemeasurement#ResourceNotFoundException` with HTTP 404.

Related open issue, which does NOT cover this cause: `20261127T214602Z-partnercentral-revenue-measurement-every-rpcv2cbor-request-to-partnercentral-revenue-measurement-is.md` was filed when the emulator answered 404 `UnknownService` for this service, and its replay keys for GetRevenueAttributionAllocationsTask cover only `$.Message`, `$.Reason`, `$.__type` and `$headers.content-type` — not `status`, which matched by coincidence at 404 then. The emulator's refusal is now a 403, so this cluster's divergence key includes `status` and the replay reports `owned_by: []` for it: it is net-new and unowned.

Traces: partnercentral-revenue-measurement-start-allocations-task-validation-refusals#task#7.

## Evidence
Replay summary (trace set simparity-wire-aws-v1): emulator_up true, bootstrap_signal false, fixtures_replayed 3, steps_total 18, steps_passed 0, steps_mismatched 18, score_pct 0.0, divergence_count 10. Nine of the ten clusters are owned by an existing open issue; this one reports `owned_by: []` and `stub_path: ""`.

Divergence cluster, verbatim: service `partnercentral-revenue-measurement`, operation `GetRevenueAttributionAllocationsTask`, verdict mismatch, fixture_id `partnercentral-revenue-measurement-start-allocations-task-validation-refusals`, step_key `task#7`, expected_status 404, actual_status 403, affected_count 1, divergence_key `service=partnercentral-revenue-measurement|GetRevenueAttributionAllocationsTask|status=404->403|keys=$.Message,$.Reason,$.__type,status`.

detail:
  status: expected 404, got 403
  $.__type: value_mismatch (expected 'com.amazonaws.partnercentralrevenuemeasurement#ResourceNotFoundException', got 'AccessDenied')
  $.Message: missing (expected "Revenue attribution ra-a94c61033c0f7 doesn't exist. Verify the ID and try again.", got None)   [the `ra-...` token is the request's RevenueAttributionIdentifier, a per-run value; the requirement is the surrounding fixed text with that id substituted]
  $.Reason: missing (expected 'RESOURCE_NOT_FOUND', got None)

Actual body observed on this service's steps (quoted from the UntagResource cluster of the same replay, which diffs whole bodies): {'__type': 'AccessDenied', 'message': 'Sign the request with the emulator credentials'}.

Model facts cited (smithy_query):
  service_info — PartnerCentralRevenueMeasurement, version 2022-07-26, protocols [rpcv2Cbor], sdkId "PartnerCentral Revenue Measurement", endpointPrefix partnercentral-prm, arnNamespace partnercentral, sigv4Name partnercentral, authSchemes [sigv4, sigv4a], common_errors [AccessDeniedException, InternalServerException, ResourceNotFoundException, ThrottlingException, ValidationException].
  operation GetRevenueAttributionAllocationsTask — readonly: true, errors include ResourceNotFoundException (errorKind client, httpError 404) and AccessDeniedException (client, 403); input requires Catalog and RevenueAttributionIdentifier (@length 16..1011, @pattern ^(arn:[a-z-]+:partnercentral:[a-z0-9-]+:[0-9]{12}:catalog/[a-zA-Z]+/revenue-attribution/ra-[a-z0-9]{13}|ra-[a-z0-9]{13})$); http binding inert (rpcv2Cbor).
  shape ResourceNotFoundException — structure, errorKind client, httpError 404, Message required, Reason required (enum ResourceNotFoundExceptionReason values [RESOURCE_NOT_FOUND]).
  shape AccessDeniedException — structure, errorKind client, httpError 403, Message required, Reason required — note the emulator's `AccessDenied` code is not this shape.

## Steps to Reproduce
1. Clone this branch, build and boot the emulator, then replay the wire corpus `simparity-wire-aws-v1`. Observe score_pct 0.0 with all 18 steps of the three partnercentral-revenue-measurement fixtures mismatched, each answered HTTP 403 with `{"__type":"AccessDenied","message":"Sign the request with the emulator credentials"}`.
2. Isolate this step: replay fixture `partnercentral-revenue-measurement-start-allocations-task-validation-refusals`, step `task#7` — a GetRevenueAttributionAllocationsTask call whose RevenueAttributionIdentifier is a well-formed but nonexistent `ra-<13 lowercase alnum>` id. Expected: HTTP 404, `content-type: application/cbor`, CBOR map with `__type` = `com.amazonaws.partnercentralrevenuemeasurement#ResourceNotFoundException`, `Reason` = `RESOURCE_NOT_FOUND`, `Message` = `Revenue attribution <that id> doesn't exist. Verify the ID and try again.`. Observed: HTTP 403, `__type` = `AccessDenied`, no `Message`, no `Reason`.
3. Equivalent single request (the SDK cannot be used while the body is not CBOR):
   curl -sS -D- -X POST "<emulator endpoint>/service/PartnerCentralRevenueMeasurement/operation/GetRevenueAttributionAllocationsTask" -H 'smithy-protocol: rpc-v2-cbor' -H 'content-type: application/cbor' -H 'accept: application/cbor' -H 'authorization: AWS4-HMAC-SHA256 Credential=<key>/<date>/us-east-1/partnercentral/aws4_request, SignedHeaders=..., Signature=...' --data-binary @<cbor body for {"Catalog":"Sandbox","RevenueAttributionIdentifier":"ra-0000000000000"}>
4. Fix the credential-acceptance layer so a signed request for this service reaches the operation (the credential scope carries sigv4Name `partnercentral`, not endpointPrefix `partnercentral-prm`), and make any genuine denial render the modeled `AccessDeniedException` (required Message + Reason) in CBOR.
5. Then make GetRevenueAttributionAllocationsTask's lookup of an unknown id return the modeled ResourceNotFoundException with HTTP 404, `Reason` = RESOURCE_NOT_FOUND and the message above.
6. Re-replay `partnercentral-revenue-measurement-start-allocations-task-validation-refusals#task#7` and confirm it passes.
