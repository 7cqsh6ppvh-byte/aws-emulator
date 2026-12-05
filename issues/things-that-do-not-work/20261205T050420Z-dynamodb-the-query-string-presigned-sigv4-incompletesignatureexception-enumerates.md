Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: dynamodb.incomplete-sigv4-signature-lists-missing-components
Issue-Shape-Id: com.amazonaws.dynamodb#DynamoDB_20120810
Issue-Key: dynamodb.incomplete-sigv4-signature-lists-missing-components|run#33|AssertionError|assert body.get("message") == expected_query, (
Issue-Commit: c72428f0d3539f04ed442e7cd7e85f5df242dd5c

# dynamodb: the query-string (presigned) SigV4 IncompleteSignatureException enumerates the wrong missing parameters — an empty X-Amz-Algorithm is counted as present and the components are listed in the wrong order

> _Note: this issue was identified against the code base at commit `c72428f0d3539f04ed442e7cd7e85f5df242dd5c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeTable

## Description
One net-new root cause in the DynamoDB HTTP front door's query-string (presigned) SigV4 validation. Grounded in a failing check listed under '### dynamodb'. Related, but NOT covering this cause: the fixed issue 20261117T172826Z-dynamodb-5-net-new-causes-malformed-sigv4-answers.md (Cause 1) made the single-missing-parameter query form answer 400 IncompleteSignatureException, and the header-form steps of this check now pass; what still diverges is the MULTI-missing enumeration and the treatment of a present-but-empty SigV4 query parameter. This is not a refusal left in place by that fix: the call is correctly refused 400 with __type 'com.amazon.coral.service#IncompleteSignatureException', only the message text is wrong.

Cause 1 of 1: a query-string-signed request that carries X-Amz-Algorithm with an EMPTY value and no other SigV4 query parameter is refused with a message that omits 'X-Amz-Algorithm' and lists the remaining components in a different order than AWS.
AWS: recorded behavior only — the Smithy model carries no shape for this refusal (IncompleteSignatureException is a coral service-common error, so neither its message nor the ordering is modelled). The recording shows HTTP 400, __type 'com.amazon.coral.service#IncompleteSignatureException', and a message that is a concatenation of one fixed sentence per missing query parameter followed by one fixed trailing sentence: "AWS query-string parameters must include '<param>'. " repeated, then "Re-examine the query-string parameters." The variable part is only the parameter name in each sentence and which sentences appear; the sentence template and the trailer are fixed text. AWS treats a SigV4 query parameter present with an empty value as NOT supplied, so X-Amz-Algorithm= yields a sentence for X-Amz-Algorithm, and AWS emits the sentences in the fixed component order X-Amz-Algorithm, X-Amz-Credential, X-Amz-Signature, X-Amz-SignedHeaders, X-Amz-Date (NOT alphabetical and NOT the order the parameters appear in the request).
Emulator: answers the same status and __type but the message is "AWS query-string parameters must include 'X-Amz-Credential'. AWS query-string parameters must include 'X-Amz-Date'. AWS query-string parameters must include 'X-Amz-SignedHeaders'. AWS query-string parameters must include 'X-Amz-Signature'. Re-examine the query-string parameters." — X-Amz-Algorithm is missing from the enumeration entirely (the empty-valued parameter is counted as supplied) and the four sentences it does emit are in a different order (Credential, Date, SignedHeaders, Signature).
Why: a client or SDK that parses this message to tell the user which signing components it failed to attach is told that X-Amz-Algorithm was fine when it was not, so the one parameter the request actually sent wrongly is the one never reported; and any consumer that compares the refusal message against AWS's (log assertions, conformance tooling, error-string matching) sees a different string for the same request. The status and error code being right makes the divergence silent.
Fix: the shared HTTP front-door SigV4 authentication layer's query-string (presigned) parameter validation — specifically where it decides whether a SigV4 query parameter is 'present' (an empty value must count as absent) and where it assembles the IncompleteSignatureException message, which must emit the per-parameter sentences in AWS's fixed component order (Algorithm, Credential, Signature, SignedHeaders, Date) and end with the fixed 'Re-examine the query-string parameters.' sentence.
Traces: dynamodb.incomplete-sigv4-signature-lists-missing-components (step 3 of that check; steps 1, 2 and 4 — the header-form enumerations and the signed positive control — pass).

## Evidence
From the behavioral replay, check dynamodb.incomplete-sigv4-signature-lists-missing-components:

check_dynamodb_incomplete_sigv4_signature_lists_missing_components.py, line 181:
  assert body.get("message") == expected_query
AssertionError: message was "AWS query-string parameters must include 'X-Amz-Credential'. AWS query-string parameters must include 'X-Amz-Date'. AWS query-string parameters must include 'X-Amz-SignedHeaders'. AWS query-string parameters must include 'X-Amz-Signature'. Re-examine the query-string parameters.", expected "AWS query-string parameters must include 'X-Amz-Algorithm'. AWS query-string parameters must include 'X-Amz-Credential'. AWS query-string parameters must include 'X-Amz-Signature'. AWS query-string parameters must include 'X-Amz-SignedHeaders'. AWS query-string parameters must include 'X-Amz-Date'. Re-examine the query-string parameters."

Request that produced it: POST to the DynamoDB endpoint with query string 'X-Amz-Algorithm=' (empty value), headers content-type: application/x-amz-json-1.0 and x-amz-target: DynamoDB_20120810.DescribeTable, no Authorization header.

Status (400) and __type ('com.amazon.coral.service#IncompleteSignatureException') matched — the check's earlier assertions on both passed. Fixed text of the message: "AWS query-string parameters must include '" + <param> + "'. " per missing component and the trailing "Re-examine the query-string parameters."; the only variable parts are the parameter names and which components are missing, both derived from the request. The emulator's divergence is a missing X-Amz-Algorithm sentence plus a different sentence order.

## Steps to Reproduce
1. Build and boot the emulator, then replay the behavioral suite (run_behavioral_suite).
2. Re-run dynamodb.incomplete-sigv4-signature-lists-missing-components; it fails at step 3 of the check.
3. Manual repro: POST to the DynamoDB endpoint at URL '<endpoint>?X-Amz-Algorithm=' with headers 'content-type: application/x-amz-json-1.0' and 'x-amz-target: DynamoDB_20120810.DescribeTable', body {"TableName": "<any table>"}, and NO Authorization header.
4. Observe HTTP 400 with __type 'com.amazon.coral.service#IncompleteSignatureException' (correct) but a message that omits the 'X-Amz-Algorithm' sentence and orders the others Credential, Date, SignedHeaders, Signature.
5. AWS names all five missing components in the order Algorithm, Credential, Signature, SignedHeaders, Date and ends with 'Re-examine the query-string parameters.'
