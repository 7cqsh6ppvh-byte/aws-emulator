Issue-Source: trace-sweep-divergence
Issue-Trace: s3c-account-id-host-prefix-is-authorized-before-the-request
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: s3c-account-id-host-prefix-is-authorized-before-the-request
Issue-Shape-Id: com.amazonaws.s3control#AWSS3ControlServiceV20180820
Issue-Key: s3control|GetAccessPoint|4xx->2xx|$.ErrorResponse
Issue-Key: s3control|GetAccessPoint|4xx->2xx|status
Issue-Key: s3control|GetAccessPoint|4xx->4xx|$.ErrorResponse.Error.AccountId
Issue-Key: s3control|GetAccessPoint|4xx->4xx|$.ErrorResponse.Error.Code
Issue-Key: s3control|GetAccessPoint|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Key: s3control|GetAccessPoint|4xx->4xx|status
Issue-Key: s3control|ListAccessPoints|4xx->2xx|$.ErrorResponse
Issue-Key: s3control|ListAccessPoints|4xx->2xx|status
Issue-Commit: 124eefe308aec2c70c537db9309eb1686f4a6e65

# s3control: the account id in the host prefix / x-amz-account-id is never authorized before the request is served (3 causes)

> _Note: this issue was identified against the code base at commit `124eefe308aec2c70c537db9309eb1686f4a6e65`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetAccessPoint, ListAccessPoints

## Description
Every account-scoped s3control operation carries the AccountId both as the modeled @endpoint(hostPrefix "{AccountId}.") host label and as the @httpHeader("x-amz-account-id") member (Smithy com.amazonaws.s3control#AWSS3ControlServiceV20180820, restXml; GetAccessPoint input AccountId: target AccountId, httpHeader x-amz-account-id, hostLabel true, required, pattern ^\d{12}$, endpoint.hostPrefix "{AccountId}."; ListAccessPoints identical). AWS authorizes that account id FIRST: when the caller is not authorized for the account id the request names, the request is refused with HTTP 403 and the service's XML error envelope, and no resource lookup and no state read ever happens. The emulator instead ignores the account id entirely and serves the request against whatever state it holds, so the authorization step is simply absent. This bundle has 3 causes; all three must be closed.

Cause 1 of 3: GetAccessPoint serves an access point for an account id the caller is not authorized for, instead of refusing it with 403 AccessDenied.
AWS: recorded behavior only (GetAccessPoint binds no errors in the Smithy model; AccessDenied is the service-common restXml refusal). The recorded response is HTTP 403 with body <ErrorResponse><Error><Code>AccessDenied</Code><Message>Access Denied</Message><AccountId>...</AccountId></Error><RequestId>...</RequestId><HostId>...</HostId></ErrorResponse>. Fixed text of that message class: Code exactly "AccessDenied" and Message exactly "Access Denied"; the only variable parts are Error.AccountId, which is the 12-digit account id taken from the request (its host-prefix label / x-amz-account-id header, validated against pattern ^\d{12}$), and RequestId/HostId, which are per-run values and are not a requirement. The refusal is returned before the access point is looked up, so nothing about the existence or contents of the named access point is revealed.
Emulator: HTTP 200 with the normal GetAccessPointResult body — no ErrorResponse element at all (replay: "status: expected 403, got 200; $.ErrorResponse: missing").
Why: a client relying on AWS's behavior believes it must hold permissions for the account id it addresses. Against the emulator any caller reads another account's access-point configuration (bucket, network origin, VPC configuration, public-access block, ARN), so cross-account isolation is unobservable and a negative test for AccessDenied never fires — code paths that handle 403 are never exercised and an authorization regression in the client passes.
Fix: the s3control request pipeline that resolves the AccountId host label / x-amz-account-id header must authorize it against the calling identity before dispatch, and the s3control error serializer must emit the restXml ErrorResponse envelope with Code AccessDenied, Message "Access Denied" and the request's account id in Error.AccountId at HTTP 403. This belongs ahead of the GetAccessPoint handler, not inside it.
Traces: s3c-account-id-host-prefix-is-authorized-before-the-request#task#4.

Cause 2 of 3: with an unauthorized account id, GetAccessPoint performs the existence lookup anyway and answers 404 NoSuchAccessPoint, so authorization is ordered after resource resolution.
AWS: recorded behavior only. For a name that does not exist under an account id the caller may not use, AWS still answers HTTP 403 with Code "AccessDenied", Message "Access Denied" and Error.AccountId = the account id from the request — the same refusal as Cause 1 — precisely because authorization precedes existence. The existence of a resource under another account is never disclosed.
Emulator: HTTP 404 with Code "NoSuchAccessPoint" and Message "The specified accesspoint does not exist", and no Error.AccountId member (replay: "status: expected 403, got 404; $.ErrorResponse.Error.Code: expected 'AccessDenied', got 'NoSuchAccessPoint'; $.ErrorResponse.Error.Message: expected 'Access Denied', got 'The specified accesspoint does not exist'; $.ErrorResponse.Error.AccountId: missing").
Why: the status (404 vs 403) and the error code differ, so a client's retry/branch logic takes the wrong path, and the response is an existence oracle: a caller can enumerate which access-point names exist under an account it has no rights to by distinguishing NoSuchAccessPoint from AccessDenied. A client that treats NoSuchAccessPoint as "safe to create" will act on an answer AWS would never have given it.
Fix: order the account-id authorization check before the access-point lookup in the s3control request pipeline, and include the Error.AccountId member in the AccessDenied envelope; the NoSuchAccessPoint mapping in the GetAccessPoint handler must only be reachable once the account id is authorized.
Traces: s3c-account-id-host-prefix-is-authorized-before-the-request#task#5.

Cause 3 of 3: ListAccessPoints lists access points for an account id the caller is not authorized for instead of refusing with 403 AccessDenied.
AWS: recorded behavior only (ListAccessPoints binds no errors; Smithy: GET /v20180820/accesspoint, endpoint.hostPrefix "{AccountId}.", AccountId as x-amz-account-id @hostLabel, pattern ^\d{12}$). The recorded response is HTTP 403 with the same envelope: Code "AccessDenied", Message "Access Denied", Error.AccountId = the request's 12-digit account id, plus per-run RequestId/HostId. No AccessPointList is produced.
Emulator: HTTP 200 with a ListAccessPointsResult body and no ErrorResponse (replay: "status: expected 403, got 200; $.ErrorResponse: missing").
Why: the collection-level read leaks the whole access-point inventory associated with an account id the caller may not use, and a client that depends on the 403 to detect a misconfigured account id silently proceeds against the wrong account's inventory.
Fix: the same pre-dispatch account-id authorization in the s3control request pipeline, applied uniformly to every operation carrying the {AccountId}. host prefix (list operations included), with the AccessDenied restXml envelope emitted at 403.
Traces: s3c-account-id-host-prefix-is-authorized-before-the-request#task#8.

No open issue covers these. The open s3control issues describe either host-prefix reachability (20261116T222947Z-s3control-the-account-id-host-prefix-every-operation.md and the other '{AccountId}. host prefix is unserved' entries, which are about the emulator announcing no address for the prefixed host — here the host-prefixed requests WERE delivered and answered) or response-body/enforcement divergences reached over the bare authority (20261022T213144Z-s3control-access-points-directory-bucket-listing-job-object.md, 20261103T080052Z-s3control-s3-policy-enforcement-and-batch-operations-diverge.md). None of them states that the account id must be authorized before the request is served. The Batch Operations divergences in this same replay are owned by 20261029T192817Z-s3control-batch-operations-jobs-never-settle-and-refuse.md and are not re-filed here.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator (score 94.7%; fixture s3c-account-id-host-prefix-is-authorized-before-the-request):

Cause 1 — step task#4, GetAccessPoint, verdict mismatch:
  expected status 403, actual 200
  expected body: {'ErrorResponse': {'Error': {'Code': 'AccessDenied', 'Message': 'Access Denied', 'AccountId': '<12-digit account id from the request>'}, 'RequestId': '<per-run>', 'HostId': '<per-run>'}}
  actual body: no ErrorResponse element ($.ErrorResponse: missing) — the success result was served instead.

Cause 2 — step task#5, GetAccessPoint, verdict mismatch:
  expected status 403, actual 404
  $.ErrorResponse.Error.Code: expected 'AccessDenied', got 'NoSuchAccessPoint'
  $.ErrorResponse.Error.Message: expected 'Access Denied', got 'The specified accesspoint does not exist'
  $.ErrorResponse.Error.AccountId: expected the request's 12-digit account id, got None (member absent)

Cause 3 — step task#8, ListAccessPoints, verdict mismatch:
  expected status 403, actual 200
  expected body: {'ErrorResponse': {'Error': {'Code': 'AccessDenied', 'Message': 'Access Denied', 'AccountId': '<12-digit account id from the request>'}, 'RequestId': '<per-run>', 'HostId': '<per-run>'}}
  actual body: no ErrorResponse element — the access-point list was served instead.

In all three steps the only differences that matter are the HTTP status, the error code, the error message and the presence of Error.AccountId; the RequestId/HostId values in the recording are per-run and are not asserted as requirements. Model backing: smithy_query(operation=GetAccessPoint,ListAccessPoints) on services/service-com-amazonaws-s3control-awss3controlservicev20180820 shows both operations take AccountId as required httpHeader x-amz-account-id + hostLabel with pattern ^\d{12}$ under endpoint.hostPrefix "{AccountId}.", and declare no modeled errors — so AccessDenied is the service-common restXml refusal, taken from the recorded responses.

## Steps to Reproduce
1. Clone the repo and boot the emulator (the s3control data listener must answer).
2. Replay the wire fixture s3c-account-id-host-prefix-is-authorized-before-the-request from trace set simparity-wire-aws-v1.
3. Step task#4 — GET /v20180820/accesspoint/<name> addressed with the account-id host prefix and x-amz-account-id for an account id the caller is not authorized for. Expect HTTP 403 with <ErrorResponse><Error><Code>AccessDenied</Code><Message>Access Denied</Message><AccountId><that account id></AccountId></Error>...; observe HTTP 200 and the GetAccessPointResult body.
4. Step task#5 — the same request for an access-point name that does not exist under that account id. Expect the identical 403 AccessDenied envelope (authorization precedes existence); observe HTTP 404 with Code NoSuchAccessPoint / Message 'The specified accesspoint does not exist' and no Error.AccountId.
5. Step task#8 — GET /v20180820/accesspoint (ListAccessPoints) with the same unauthorized account id. Expect HTTP 403 AccessDenied; observe HTTP 200 with an AccessPointList.
6. After the fix, re-replay the fixture and confirm steps task#4, task#5 and task#8 all return 403 with Code 'AccessDenied', Message 'Access Denied' and Error.AccountId set to the account id carried by the request.
