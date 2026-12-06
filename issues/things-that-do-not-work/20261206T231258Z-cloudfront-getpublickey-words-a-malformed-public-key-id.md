Issue-Source: trace-sweep-divergence
Issue-Trace: cloudfront-get-public-key-wrong-resource-type-id-rejected
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cloudfront-get-public-key-wrong-resource-type-id-rejected cloudfront-public-key-and-key-group-lifecycle
Issue-Shape-Id: com.amazonaws.cloudfront#Cloudfront2020_05_31
Issue-Key: cloudfront|GetPublicKey|4xx->4xx|$.ErrorResponse.Error.Message
Issue-Commit: 62b50c7fae277de947cc1754901399e46fb10fe4

# CloudFront GetPublicKey words a malformed public-key id as an absent public key

> _Note: this issue was identified against the code base at commit `62b50c7fae277de947cc1754901399e46fb10fe4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetPublicKey

## Description
ONE net-new wire cause (1 of 1), covering a single divergence cluster with two affected steps. On the single-resource public-key read route the emulator reports a request whose identifier is not in the public-key id form as an ABSENT RESOURCE, where AWS refuses the identifier itself with the fixed sentence 'Id format is invalid'. The cluster is reported with stub_path empty and owned_by empty, so no open issue carries its replay key.

Related but NOT covering: open issue 20261203T052744Z-cloudfront-originaccesscontrol-and-fle-profile-config-reads-word-a.md describes exactly this inversion on GetOriginAccessControl and GetFieldLevelEncryptionProfileConfig and carries only those two routes' replay keys; the public-key read route appears in neither it nor any other open issue. Note the open issues pinned the OTHER way on sibling routes - 20261204T074325Z-cloudfront-reopens-getoriginaccesscontrolconfig-still-words-a-well-formed--r2.md and 20261205T080246Z-cloudfront-getfieldlevelencryptionconfig-words-a-well-formed-absent-config.md require a WELL-FORMED but unknown id to keep the absent-resource sentence - so this must be fixed as a decision between two branches, not by swapping the sentence wholesale.

Cause 1 of 1: GetPublicKey reports an identifier that is not in the CloudFront public-key id form as an absent public key.
AWS: HTTP 404 with ErrorResponse.Error.Message 'Id format is invalid'. Smithy (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json): GetPublicKey is GET /2020-05-31/public-key/{Id}, success code 200, input Id @required @httpLabel (plain string, no @pattern/@length); modeled errors are AccessDenied (403) and NoSuchPublicKey (404, doc 'The specified public key doesn't exist.'). The model constrains the id's form in no way and models no malformed-identifier error, so the form refusal is recorded behavior only: for an identifier belonging to another resource kind (the fixture crosses a non-public-key id onto this route), AWS answers 404 whose message states that the id's FORMAT is invalid rather than that the public key does not exist. Message anatomy: 'Id format is invalid' is fixed text in full - no id, name, value, limit or member name from the request or from state is interpolated - so reproducing the sentence verbatim is the whole requirement. Status (404) and the ErrorResponse envelope did not diverge; only Error.Message did.
Emulator: answers 404 with Error.Message 'The specified CloudFront public key does not exist.' - the absent-resource sentence for a request AWS refuses on the identifier's form.
Why: the two sentences drive opposite client behavior. 'Id format is invalid' tells the caller its own id handling is broken and the request can never succeed as written; the absent-resource sentence tells the caller the key is gone, so create-if-absent logic creates a duplicate public key for an id it can never address, and idempotent teardown that matches the not-found wording silently swallows a request it never performed. Tests and scripts that branch on the message text take the wrong branch, and no read can tell a bad identifier apart from a deleted key.
Fix: GetPublicKey's request validation in the cloudfront public-key component (GET /2020-05-31/public-key/{Id}) - apply the id-form predicate ahead of the state lookup and emit the fixed 'Id format is invalid' sentence for an identifier that is not in the public-key id form, keeping NoSuchPublicKey with 'The specified CloudFront public key does not exist.' for a WELL-FORMED id that names no key, so both branches stay separately decidable.
Traces: cloudfront-get-public-key-wrong-resource-type-id-rejected#task#3 (representative) and cloudfront-public-key-and-key-group-lifecycle#task#10 (same cluster, same divergence key).

The specific identifiers the fixtures send are per-run values and are not requirements; the requirements are the 404 status, the error envelope, the fixed sentence of each error class, and that the form refusal is selected before the state lookup on this route.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true (/__admin/health answered 200 and the data listener accepts), 205 fixtures replayed, 1442 steps, 1388 passed, 54 mismatched, 40 diverged steps, 20 divergence clusters (all cloudfront), score 96.3%. Nineteen clusters are reported owned by open issues; this one is reported with stub_path empty and owned_by empty.

Cause 1 - GetPublicKey (404 -> 404; 2 affected steps):
  fixture cloudfront-get-public-key-wrong-resource-type-id-rejected, step task#3 (representative)
  also affected: cloudfront-public-key-and-key-group-lifecycle#task#10
  expected: $.ErrorResponse.Error.Message 'Id format is invalid'
  actual:   $.ErrorResponse.Error.Message 'The specified CloudFront public key does not exist.'
  divergence_key: service=cloudfront|GetPublicKey|status=404->404|keys=$.ErrorResponse.Error.Message
  verdict: mismatch; expected_status 404, actual_status 404 - status and envelope agree, only Error.Message diverges.

Model evidence (services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json):
  GetPublicKey - GET /2020-05-31/public-key/{Id}, success code 200; input Id @required @httpLabel (plain string, no @pattern/@length); errors AccessDenied(403), NoSuchPublicKey(404).
  NoSuchPublicKey - client error, httpError 404, member Message, doc 'The specified public key doesn't exist.'
The route models no malformed-identifier error, so 'Id format is invalid' is recorded behavior only - but it is what AWS answered for these requests.

Message anatomy: both sentences quoted above are FIXED text in full for their error class; nothing from the request or from state is interpolated into either, so neither carries a per-run value and both are reproducible verbatim.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from that checkout; replay the wire corpus with replay_wire_corpus (trace set simparity-wire-aws-v1).
2. Replay fixture cloudfront-get-public-key-wrong-resource-type-id-rejected to step task#3 - GET /2020-05-31/public-key/{Id} with an identifier belonging to another resource kind. Expected 404 with ErrorResponse.Error.Message 'Id format is invalid'; observed 404 with 'The specified CloudFront public key does not exist.'
3. Replay the other member of the same cluster, cloudfront-public-key-and-key-group-lifecycle step task#10, which exercises the same route and must answer the same way.
4. Positive control: GET the same route with a WELL-FORMED CloudFront public-key id that names no key - that must keep answering 404 NoSuchPublicKey with 'The specified CloudFront public key does not exist.'
5. Regression control: the routes pinned the other way by open issues 20261204T074325Z-cloudfront-reopens-getoriginaccesscontrolconfig-still-words-a-well-formed--r2.md (GetOriginAccessControlConfig) and 20261205T080246Z-cloudfront-getfieldlevelencryptionconfig-words-a-well-formed-absent-config.md (GetFieldLevelEncryptionConfig) must not regress - a well-formed absent id there still answers the absent-resource sentence.
6. Confirm the modeled contract with smithy_query(query='operation', operation='GetPublicKey', model_path='services/service-com-amazonaws-cloudfront-cloudfront2020-05-31/smithy-model/com-amazonaws-cloudfront-cloudfront2020-05-31.json').
7. Re-replay cloudfront-get-public-key-wrong-resource-type-id-rejected#task#3 and cloudfront-public-key-and-key-group-lifecycle#task#10; the single cause must close before submitting.
