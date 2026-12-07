Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge|run#10|EgressRefused|before = kvs.describe_key_value_store(KvsARN=kvs_arn)
Issue-Commit: ba182c962ac35f75c510907dc5449d16fbef5959

# REOPENS: the CloudFront KeyValueStore data plane is still announced/addressed on an account-id-prefixed host the emulator does not serve, so the KVS-at-the-edge check is refused before any call

> _Note: this issue was identified against the code base at commit `ba182c962ac35f75c510907dc5449d16fbef5959`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeKeyValueStore

## Description
REOPENS issues/things-that-now-work/20261204T185625Z-cloudfront-2-net-new-causes-the-keyvaluestore-data--r2.md: its fix left the call refused. (That bundle's cause 2 — the Comment-vs-MinTTL refusal precedence — does pass now; its cause 1, the check named below, still reaches no verdict. The split-out record 20261202T063641Z-cloudfront-keyvaluestore-the-data-plane-host-a-client-derives-resolves-nowhere.md carries the same check id and is also marked resolved, so the issue log currently reports a still-failing check as working. This is not described as a new defect.)

Cause 1 of 1: the cloudfront-keyvaluestore data-plane address reached for a key value store created through the CloudFront control plane is a host carrying a leading DNS label (the KvsARN's account id) ahead of the endpoint authority, and nothing is served there, so the first data-plane call is refused before it is emitted and nothing of the KVS surface or of a function's cf.kvs() read is exercised. Failing check: cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge.

AWS: Smithy (com.amazonaws.cloudfrontkeyvaluestore#CloudFrontKeyValueStore, version 2022-07-26, restJson1, endpointPrefix cloudfront-keyvaluestore, arnNamespace key-value-store, endpointResolution.endpointRuleSet = true with authSchemes sigv4a) binds all six data-plane operations — DescribeKeyValueStore, GetKey, PutKey, DeleteKey, ListKeys, UpdateKeys — to a host the endpoint rules build from the KvsARN the request carries: the ARN's account id is prepended as a leading DNS label to the endpoint authority the client was pointed at, and AWS answers on that virtual host. CloudFront's CreateKeyValueStore returns the ARN that resolution reads, PutKey writes a key, and a cloudfront-js-2.0 function whose single KeyValueStoreAssociation names that store reads the key through cf.kvs() and returns it from TestFunction. The address FORM is environment-specific and is not a requirement; the requirement is that the address reached for a store the service minted is an address the service answers on.

Emulator: the run is refused at the address itself — 'Error: CapabilityNotOffered: the target serves no address for <account-id>.<endpoint-host>' / 'simparity.egress.EgressRefused: egress refused: '<account-id>.<endpoint-host>' is not the endpoint under test (<endpoint-host>); an emulator run may reach only the emulator. If the host came from a URL the emulator returned, the emulator announces an address other than the endpoint it is reached on'. The refusal lands on the FIRST data-plane call (DescribeKeyValueStore(KvsARN=...)), so PutKey, GetKey and TestFunction never run. The literal account id (000000000000) and loopback authority (127.0.0.1) in this replay are per-run values; the fixed part of the divergence is that the reached host carries a label ahead of the served authority, and the emulator serves no address there.

Why: a client cannot write or read a single key. The whole key-value-store feature — the data plane and a CloudFront Function's cf.kvs() read of an associated store — is unreachable rather than merely wrong, and a client following the ARN the control plane handed it never gets an HTTP response at all.

Fix: the cloudfront-keyvaluestore endpoint announcement/claiming for a store minted by CloudFront's CreateKeyValueStore — the account-labelled host the modelled endpoint rules derive from the KvsARN must be an address the emulator both announces and is reachable on (host claiming/listener and the process certificate's names, plus whatever the control plane puts in the ARN's account segment that resolution reads). The prior resolution concluded the remaining half sits outside this repository; the check still fails, so the gap is unclosed and needs either an emulator-side address that resolves or an explicit disposition. Sibling open records of the same account-id-label defect, which do NOT carry this check id: 20261117T143723Z-cloudfront-cloudfront-keyvaluestore-s3-the-cloudfront-keyvaluestore-data.md and 20261116T223611Z-cloudfront-keyvaluestore-data-plane-is-unaddressable-the-sdk.md.

Traces: cloudfront.cf-keyvaluestore-put-key-visible-to-function-at-edge (the suite also shows the same refusal shape under cloudfront.deep-cloudfront-1-cf-edge-fn-kvs-put-key-serves-new-value and the two cloudfront__cloudfront-keyvaluestore__s3 checks, which are owned by other open issues and are not claimed here).

## Evidence
Expected: after cloudfront.CreateKeyValueStore(Name=...) reaches Status READY, a cloudfront-keyvaluestore client reaches the store's data plane: DescribeKeyValueStore(KvsARN=...) returns ItemCount 0 and an ETag, PutKey(Key, Value, IfMatch=<that ETag>) returns ItemCount 1, GetKey returns the written value, and TestFunction on a cloudfront-js-2.0 function with that one KeyValueStoreAssociation serves the value in its response body.

Actual: 'Error: CapabilityNotOffered: the target serves no address for 000000000000.127.0.0.1' then 'simparity.egress.EgressRefused: egress refused: '000000000000.127.0.0.1' is not the endpoint under test (127.0.0.1); an emulator run may reach only the emulator. If the host came from a URL the emulator returned, the emulator announces an address other than the endpoint it is reached on'. No KVS data-plane operation is executed, so no status, error code or body exists to compare. (Account id and loopback authority are per-run values.)

## Steps to Reproduce
1. cloudfront.CreateKeyValueStore(Name=<unique>, Comment=...) and poll cloudfront.DescribeKeyValueStore(Name=...) until KeyValueStore.Status == 'READY'.
2. Build a cloudfront-keyvaluestore client against the emulator endpoint and call DescribeKeyValueStore(KvsARN=<ARN returned in step 1>).
3. Observe the client resolves <account id from the ARN>.<endpoint authority> (the modelled endpoint rules prepend the ARN's account id as a DNS label) and the address is refused — CapabilityNotOffered / EgressRefused — before any HTTP request is made.
4. The remainder of the check, unreachable today: PutKey(Key='sim2real-edge-key', Value=<value>, IfMatch=<ETag>) -> ItemCount 1; GetKey -> that value; CreateFunction(Runtime='cloudfront-js-2.0', KeyValueStoreAssociations={Quantity:1, Items:[{KeyValueStoreARN:<ARN>}]}) then TestFunction -> response body equal to the written value.
