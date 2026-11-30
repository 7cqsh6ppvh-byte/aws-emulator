Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3__s3control.tag-resource-rejects-tag-key-outside-allowed-character-set
Issue-Key: s3__s3control.tag-resource-rejects-tag-key-outside-allowed-character-set|<lambda>#8|EgressRefused|lambda: s3c.tag_resource(
Issue-Commit: 3853897b7abf9690bc2cbdf250a2d4d63438cce6

# s3__s3control: the modeled s3control {AccountId}. host prefix is unserved, so TagResource's invalid-tag-key rejection check never reaches the emulator (1 cause)

> _Note: this issue was identified against the code base at commit `3853897b7abf9690bc2cbdf250a2d4d63438cce6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
TagResource

## Description
This bundle has 1 cause; it must be closed.

Note: the open issue 20261116T222947Z-s3-s3control-the-s3control-account-id-host-prefix.md describes the same root cause for the two S3<->S3 Control tagging cross-checks, but its replay keys cover only those two checks, so it does not carry this one. If that issue's fix lands, this check should be re-replayed under this issue.

Cause 1 of 1: the emulator serves no address for the account-id-prefixed s3control host that the API model mandates, so the negative-class check on TagResource tag-key validation fails at address resolution before any HTTP request is made.

AWS: Smithy (com.amazonaws.s3control#AWSS3ControlServiceV20180820, restXml): TagResource (POST /v20180820/tags/{ResourceArn+}, success 204) and ListTagsForResource (GET /v20180820/tags/{ResourceArn+}, 200) both carry @endpoint(hostPrefix: "{AccountId}.") and bind AccountId as @httpHeader("x-amz-account-id") plus @hostLabel with pattern ^\d{12}$. An AWS SDK therefore addresses '<12-digit account id>.' + the endpoint authority (real AWS: <account-id>.s3-control.<region>.amazonaws.com) and AWS answers there; the account id is a value from the request, the dot-prefix placement is fixed by the model. Per the recorded behavior for this check (API_control_TagResource), a tag key containing a character outside S3 Control's allowed set is refused with error code 'InvalidTag' and the message 'This request contains a tag key or value that isn't valid. Valid characters include the following: [a-zA-Z+-=._:/]. Tag keys can contain up to 128 characters. Tag values can contain up to 256 characters.' — that whole message is fixed text for this error class (no request or state values are interpolated into it); the modeled error list for TagResource is empty, so the code and message are recorded behavior only. The refused tag must not land (ListTagsForResource then reports no tags), while a key built only from the allowed set is accepted and reads back.

Emulator: only the bare authority is announced and served. When the SDK applies the modeled host prefix, the request is refused before leaving the client: 'CapabilityNotOffered: the target serves no address for <account id>.<endpoint host>' / simparity.egress.EgressRefused ('... is not the endpoint under test ...'). There is no HTTP status, no error code and no body at all — neither the InvalidTag refusal nor the positive-control acceptance can be observed. (The run's 000000000000 and 127.0.0.1 are per-environment values; the requirement is that <12-digit account id>.<served authority> is served.)

Why: a client that relies on AWS's modeled endpoint cannot call s3control tagging at all. Tag-key validation is unobservable: code that expects InvalidTag for a malformed key, and expects a well-formed key to be stored, instead sees a connection/resolution failure, which no SDK retry or error handler maps to an AWS error.

Fix: the emulator's HTTP front door — the set of hostnames/authorities it announces it serves and its host-based dispatch — must accept and route the modeled '{AccountId}.' prefix for the s3control endpoint (validating the host label against the x-amz-account-id header and ^\d{12}$) onto the same s3control handlers that answer on the bare authority. Once reachable, the TagResource handler's tag validation must refuse a key with a character outside [a-zA-Z+-=._:/] with the InvalidTag code and message above and leave the resource's tag set unchanged.

Traces: s3__s3control.tag-resource-rejects-tag-key-outside-allowed-character-set.

## Evidence
Behavioral suite: s3__s3control 0/3 (the other two checks are owned by 20261116T222947Z-s3-s3control-the-s3control-account-id-host-prefix.md).

[mismatch] s3__s3control.tag-resource-rejects-tag-key-outside-allowed-character-set
  Error: CapabilityNotOffered: the target serves no address for 000000000000.127.0.0.1
    File "egress.py", line 417, in resolve -> refuse(...)
    simparity.egress.EgressRefused: egress refused: '000000000000.127.0.0.1' is not the endpoint under test (127.0.0.1); an emulator run may reach only the emulator. If the host came from a URL the emulator returned, the emulator announces an address other than the endpoint it is reached on

Expected: s3control TagResource(AccountId=<account id>, ResourceArn=arn:aws:s3:::<bucket>, Tags=[{Key: 'bad#key', Value: 'x'}]) is delivered to '<account id>.<endpoint authority>' and is refused with
  Code: InvalidTag
  Message: "This request contains a tag key or value that isn't valid. Valid characters include the following: [a-zA-Z+-=._:/]. Tag keys can contain up to 128 characters. Tag values can contain up to 256 characters."
(the entire message is fixed text for this error class), ListTagsForResource then returns no tags, and TagResource with Key 'good.key:1' (allowed characters only) succeeds (204) and reads back through ListTagsForResource.

Actual: no request is made and no status/code/body exists — the account-id-prefixed host the model requires is served by nothing.

## Steps to Reproduce
1. Boot the emulator.
2. Create a bucket with S3 CreateBucket (add CreateBucketConfiguration.LocationConstraint for any region other than us-east-1).
3. With boto3's s3control client pointed at the emulator, call tag_resource(AccountId=<12-digit account id>, ResourceArn='arn:aws:s3:::<bucket>', Tags=[{'Key': 'bad#key', 'Value': 'x'}]).
4. Observe botocore address '<account id>.<emulator authority>' per the modeled @endpoint(hostPrefix "{AccountId}.") and the call fail at resolution ('the target serves no address for <account id>.<authority>') instead of returning an AWS error.
5. After the fix the host-prefixed request must route to the s3control tagging handlers, the 'bad#key' call must be refused with InvalidTag and the message above, list_tags_for_resource must report no tags, and tag_resource with Key 'good.key:1' must succeed and read back as {'good.key:1': 'x'}.
6. Re-replay s3__s3control.tag-resource-rejects-tag-key-outside-allowed-character-set.
