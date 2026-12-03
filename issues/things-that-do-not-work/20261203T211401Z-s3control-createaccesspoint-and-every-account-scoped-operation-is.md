Issue-Severity: CRITICAL
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3control.access-point-and-bucket-policy-allow-combinations-for-a-role-session
Issue-Shape-Id: com.amazonaws.s3control#AWSS3ControlServiceV20180820
Issue-Key: s3control.access-point-and-bucket-policy-allow-combinations-for-a-role-session|run#17|EgressRefused|ap_arn = s3c.create_access_point(
Issue-Commit: 02684c8ea2dc063947b518bde616b31ef7fb83ff

# s3control: CreateAccessPoint (and every account-scoped operation) is unreachable because the modeled '{AccountId}.' host prefix is not served

> _Note: this issue was identified against the code base at commit `02684c8ea2dc063947b518bde616b31ef7fb83ff`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateAccessPoint

## Description
This bundle has 1 cause; it must be closed.

Cause 1 of 1: the s3control front door serves no address for the account-id-prefixed host that the API model mandates, so a compliant SDK request for CreateAccessPoint / PutAccessPointPolicy is never delivered. Failing check: s3control.access-point-and-bucket-policy-allow-combinations-for-a-role-session.

AWS: Smithy (com.amazonaws.s3control#AWSS3ControlServiceV20180820, restXml): CreateAccessPoint is PUT /v20180820/accesspoint/{Name} with endpoint.hostPrefix "{AccountId}.", and its AccountId member is simultaneously @required, @httpHeader("x-amz-account-id") and @hostLabel with target AccountId pattern ^\d{12}$; PutAccessPointPolicy (PUT /v20180820/accesspoint/{Name}/policy) carries the identical hostPrefix and AccountId binding. Every AWS SDK therefore prepends '<12-digit account id>.' to the resolved endpoint authority for these calls: against real AWS the request is addressed to <account-id>.s3-control.<region>.amazonaws.com, and against a custom endpoint authority to <account-id>.<that authority>, which AWS answers with the operation's modeled 200 body (CreateAccessPoint: AccessPointArn + Alias) or a modeled refusal. The '<account id>.' segment is fixed only in position; its value comes from the request's AccountId member.

Emulator: the emulator announces only the bare authority it is reached on. When the SDK applies the modeled host prefix the address is refused before any HTTP request is made: 'CapabilityNotOffered: the target serves no address for <AccountId>.<endpoint-host>' / simparity.egress.EgressRefused: "egress refused: '<AccountId>.<endpoint-host>' is not the endpoint under test (<endpoint-host>); an emulator run may reach only the emulator". No HTTP status, no error code and no body are produced at all. (The run observed 000000000000.127.0.0.1; the account id and loopback authority are per-environment values, the requirement is that <AccountId>.<served authority> is served, not those literals.)

Why: a client relying on AWS's behavior cannot use s3control at all through this path. boto3, the AWS CLI and every other SDK apply the modeled hostPrefix unconditionally, so instead of a CreateAccessPoint response (or a modeled error) the caller gets a name-resolution/connection failure, and no access-point / access-point-policy authorization behavior can be exercised downstream.

Fix: the emulator's HTTP front door — the hostnames/authorities it announces and its host-based request dispatch — must accept and route the modeled '{AccountId}.' host prefix for the s3control endpoint, stripping and validating it against the x-amz-account-id header and the AccountId @hostLabel pattern ^\d{12}$, so a host-prefixed request lands on the same s3control handlers as a bare-authority request.

Related: open issue 20261116T222947Z-s3control-the-account-id-host-prefix-every-operation.md describes the same front-door cause for 33 other s3control checks, but it does not carry this check's replay key, so this check is not covered by it and is filed here.

Traces: s3control.access-point-and-bucket-policy-allow-combinations-for-a-role-session — the first s3control call, s3c.create_access_point(AccountId=account, Name=ap_name, Bucket=bucket), is refused at address resolution.

## Evidence
Behavioral suite: 0/59 passed. Check s3control.access-point-and-bucket-policy-allow-combinations-for-a-role-session [mismatch]:

  Error: CapabilityNotOffered: the target serves no address for 000000000000.127.0.0.1
    File "egress.py", line 417, in resolve -> refuse(...)
    File "egress.py", line 317, in refuse -> raise EgressRefused(...)
    simparity.egress.EgressRefused: egress refused: '000000000000.127.0.0.1' is not the endpoint under test (127.0.0.1); an emulator run may reach only the emulator. If the host came from a URL the emulator returned, the emulator announces an address other than the endpoint it is reached on

Expected: botocore resolves the host for CreateAccessPoint as '<AccountId>.' + the endpoint authority (Smithy endpoint.hostPrefix "{AccountId}.", AccountId @hostLabel pattern ^\d{12}$) and that host answers PUT /v20180820/accesspoint/{Name} with HTTP 200 and a CreateAccessPointResult carrying AccessPointArn and Alias; PutAccessPointPolicy likewise answers 200 with an empty body.

Actual: nothing is served on the host-prefixed address, so the call fails at address resolution — no HTTP status, no error code, no body. The check never gets as far as asserting its GetObject AccessDenied wording ("User: <session arn> is not authorized to perform: s3:GetObject on resource: \"<resource arn>\" because no identity-based policy allows the s3:GetObject action", where the fixed text is that sentence and the session ARN and resource ARN come from the request and emulator state).

The account id 000000000000 and the authority 127.0.0.1 in the message are per-run values; the fixed requirement is that the served authority prefixed with '<12-digit account id>.' is served and routed.

## Steps to Reproduce
1. Clone the repo and boot the emulator; confirm the s3control endpoint answers on the bare authority (e.g. PUT /v20180820/accesspoint/<name> with header x-amz-account-id: <12-digit account id>).
2. With boto3, create an s3control client against the emulator endpoint and call s3control.create_access_point(AccountId=<account id>, Name=<name>, Bucket=<existing bucket>), then s3control.put_access_point_policy(AccountId=<account id>, Name=<name>, Policy=<json>).
3. Observe botocore applies the modeled @endpoint(hostPrefix "{AccountId}.") and addresses '<account id>.<emulator authority>'; the request never reaches the emulator — under the harness it is refused with 'CapabilityNotOffered: the target serves no address for <account id>.<authority>'.
4. After the fix, both calls must route to the s3control handlers (host prefix accepted and validated against x-amz-account-id and ^\d{12}$) and return their modeled 200 responses.
5. Re-replay s3control.access-point-and-bucket-policy-allow-combinations-for-a-role-session to confirm.
