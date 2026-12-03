Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront.deploy-cloudfront-2-function-second-kvs-association-rejected
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront.deploy-cloudfront-2-function-second-kvs-association-rejected|run#28|AssertionError|assert reason == expected_reason, (
Issue-Commit: 29545458f980dde1ec91918ea033bfe6de1a23d0

# CloudFront: the >1-KeyValueStoreAssociation refusal words InvalidArgument its own way (cause 2 of this bundle; cause 1 is split out and still open)

## Resolution

Cause 2 — the refusal's wording — is FIXED: `CreateFunction`, `UpdateFunction`,
`CreateConnectionFunction` and `UpdateConnectionFunction` now refuse a configuration past the
published one-key-value-store-per-function quota with the 400 `InvalidArgument` carrying
CloudFront's own fixed sentence naming the member, `The parameter KeyValueStoreAssociations is
invalid; too many KeyValueStore associations per Function.`
(`services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/src/state/functions.rs`,
`src/state/connection_functions.rs`, covered by
`tests/all/key_value_store_association_quota.rs`). The trace
`cloudfront.deploy-cloudfront-2-function-second-kvs-association-rejected` gets past that
assertion and now diverges later, on CloudFormation's rollback of a refused resource minting a
fresh function version token — a CloudFormation rollback-scope question for every service it
provisions, left to its own record.

Cause 1 — the key value store DATA-PLANE ADDRESS and the check
`cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge` — is NOT fixed and is NOT
closed: it is split out, with its trace id and its key, into
`issues/things-that-do-not-work/20261202T063641Z-cloudfront-keyvaluestore-the-data-plane-host-a-client-derives-resolves-nowhere.md`,
which records why no emulator-side change reaches it. Cause 1's account below is kept for
context; the split record is the one that tracks it.

> _Note: this issue was identified against the code base at commit `29545458f980dde1ec91918ea033bfe6de1a23d0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeKeyValueStore

## Description
Two net-new root causes, both grounded in failing checks the suite lists under `### cloudfront`. Both must be closed before submitting.

Cause 1 of 2: the cloudfront-keyvaluestore data-plane endpoint the emulator announces for a key value store is an account-id-prefixed host (<account-id>.<emulator-host>) on which the emulator serves no address, so the first data-plane call is refused before it is made and the whole KVS-at-the-edge check reaches no verdict. (Failing check: cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge.)
  AWS: Smithy (cloudfront-keyvaluestore) binds DescribeKeyValueStore/PutKey/GetKey/DeleteKey/ListKeys/UpdateKeys to the key value store's data-plane host derived from the store's ARN, and that host is an address the service answers on; CloudFront's CreateKeyValueStore returns the ARN the SDK resolves it from. Smithy: cloudfront CreateKeyValueStore -> KeyValueStore.ARN; cloudfront FunctionConfig.KeyValueStoreAssociations binds a store to a function. The concrete host form is environment-specific and is NOT the requirement; the requirement is that the address the service announces is the address it answers on.
  Emulator: the SDK-derived data-plane host is refused outright — 'CapabilityNotOffered: the target serves no address for <account-id>.<emulator-host>' / 'EgressRefused: ... is not the endpoint under test ...; the emulator announces an address other than the endpoint it is reached on'. Nothing of DescribeKeyValueStore, PutKey, GetKey or the function's kvs read at the edge is exercised.
  Why: a client cannot read or write a single key, so no CloudFront Function that calls cf.kvs() can be exercised at all; every KVS-backed edge behaviour is unreachable, and the failure surfaces as a connection/endpoint error rather than any modeled CloudFront or KeyValueStore error.
  Fix: the cloudfront-keyvaluestore endpoint resolution/announcement (the data-plane address derived for a store must be one the emulator serves) and the listener that answers the KVS data-plane operations on it.
  Related open issues record the same account-id-host-prefix defect but do NOT carry this check: 20261117T143723Z-cloudfront-cloudfront-keyvaluestore-s3-the-cloudfront-keyvaluestore-data.md (carries only the two cloudfront__cloudfront-keyvaluestore__s3 checks) and 20261116T223611Z-cloudfront-keyvaluestore-data-plane-is-unaddressable-the-sdk.md. This cause is filed because the cloudfront-service check above is owned by neither.

Cause 2 of 2: a function configuration that associates more key value stores than the one-per-function quota allows is refused with the right status (400) and the right error class, but the emulator writes its own message text instead of AWS's. (Failing check: cloudfront.deploy-cloudfront-2-function-second-kvs-association-rejected.)
  AWS: Smithy models FunctionConfig.KeyValueStoreAssociations (Quantity + Items) with no modeled bound, and CreateFunction/UpdateFunction both declare InvalidArgument (client, httpError 400, 'An argument is invalid'); the documented quota is at most one key value store association per function. Recorded behavior: the refusal is a 400 whose message is the fixed text 'The parameter KeyValueStoreAssociations is invalid; too many KeyValueStore associations per Function.' — the whole sentence is fixed text naming the offending member (KeyValueStoreAssociations); it carries no count, no store name and no limit from the request. Through CloudFormation (AWS::CloudFront::Function) that message is wrapped verbatim as 'Resource handler returned message: "Invalid request provided: AWS::CloudFront::Function: <message> (Service: CloudFront, Status Code: 400, Request ID: <id>) (SDK Attempt Count: 1)"' with HandlerErrorCode InvalidRequest, where only the request id and request token are per-run values.
  Emulator: it returns the generic InvalidArgument prose plus a self-authored explanation — 'An argument is invalid: the configuration associates 2 key value stores with the function but at most 1 may be associated' — i.e. it drops the member name 'KeyValueStoreAssociations' and the fixed sentence, and substitutes a count-and-limit rendering of its own. Status (400) and HandlerErrorCode (InvalidRequest) match; only the message diverges.
  Why: a client (and CloudFormation itself, which surfaces the message as the stack-event reason) that matches on AWS's wording to tell a too-many-associations refusal apart from any other InvalidArgument sees an unrecognised reason; operators and tests keyed to the documented text do not match.
  Fix: the CreateFunction/UpdateFunction validation of FunctionConfig.KeyValueStoreAssociations in the CloudFront function handler — emit InvalidArgument with AWS's fixed message naming the member, not a generated count/limit sentence.

Traces: cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge (cause 1), cloudfront.deploy-cloudfront-2-function-second-kvs-association-rejected (cause 2).

## Evidence
Cause 1 — cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge
Expected: after CreateKeyValueStore reaches READY, the cloudfront-keyvaluestore client reaches the store's data plane; DescribeKeyValueStore returns ItemCount 0 and an ETag, PutKey writes the key and reports ItemCount 1, GetKey reads the value back, and TestFunction on a cloudfront-js-2.0 function with one KeyValueStoreAssociation returns that value in the response body.
Actual: 'Error: CapabilityNotOffered: the target serves no address for 000000000000.127.0.0.1' / 'simparity.egress.EgressRefused: egress refused: \'000000000000.127.0.0.1\' is not the endpoint under test (127.0.0.1); ... the emulator announces an address other than the endpoint it is reached on'. The refusal lands on the first data-plane call (kvs.describe_key_value_store(KvsARN=...)), so PutKey/GetKey/TestFunction never run. (The literal account id and loopback host/port are per-run values; the defect is announcing a host other than the served one.)

Cause 2 — cloudfront.deploy-cloudfront-2-function-second-kvs-association-rejected
Expected stack-event reason: Resource handler returned message: "Invalid request provided: AWS::CloudFront::Function: The parameter KeyValueStoreAssociations is invalid; too many KeyValueStore associations per Function. (Service: CloudFront, Status Code: 400, Request ID: <request-id>) (SDK Attempt Count: 1)" (RequestToken: <token>, HandlerErrorCode: InvalidRequest)
Actual stack-event reason: Resource handler returned message: "Invalid request provided: AWS::CloudFront::Function: An argument is invalid: the configuration associates 2 key value stores with the function but at most 1 may be associated (Service: CloudFront, Status Code: 400, Request ID: <request-id>) (SDK Attempt Count: 1)" (RequestToken: <token>, HandlerErrorCode: InvalidRequest)
Fixed text that must be reproduced: 'The parameter KeyValueStoreAssociations is invalid; too many KeyValueStore associations per Function.' — no part of it is taken from the request. Variable parts of the surrounding CFN wrapper are only the Request ID and RequestToken (per-run values, not requirements).

## Steps to Reproduce
Cause 1:
1. cloudfront.CreateKeyValueStore(Name=..., Tags=...) and poll DescribeKeyValueStore until Status == READY.
2. Build a cloudfront-keyvaluestore client and call DescribeKeyValueStore(KvsARN=<ARN from step 1>).
Observed: the SDK resolves the data-plane host the emulator announced (<account-id> prefixed onto the emulator host); the emulator serves no address there, so the call is refused with CapabilityNotOffered/EgressRefused before any KVS operation is attempted. Expected: DescribeKeyValueStore answers with ItemCount/ETag, then PutKey + GetKey round-trip the value and TestFunction on a function with that KeyValueStoreAssociation serves it.

Cause 2:
1. Create a CloudFront Function (runtime cloudfront-js-2.0) with one KeyValueStoreAssociation via a CloudFormation stack (AWS::CloudFront::Function).
2. Update the stack so FunctionConfig.KeyValueStoreAssociations carries two associations (Quantity 2).
Observed: the resource goes UPDATE_FAILED with reason message 'An argument is invalid: the configuration associates 2 key value stores with the function but at most 1 may be associated'. Expected: the same 400/InvalidRequest refusal carrying AWS's message 'The parameter KeyValueStoreAssociations is invalid; too many KeyValueStore associations per Function.'
