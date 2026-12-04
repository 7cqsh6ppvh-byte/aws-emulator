Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: s3.bucket-acl-with-101-grants-rejected-and-100-kept s3.object-acl-with-101-grants-rejected-and-100-kept s3.put-bucket-acl-with-101-grants-rejected s3.put-object-acl-over-100-grants-rejected s3.put-object-acl-policy-without-owner-rejected s3.put-object-acl-unknown-permission-value-rejected s3.access-log-target-grant-malformed-canonical-id-rejected s3.access-log-target-grant-unknown-group-uri-rejected
Issue-Shape-Id: com.amazonaws.s3#AmazonS3
Issue-Key: s3.bucket-acl-with-101-grants-rejected-and-100-kept|run#17|AssertionError|assert got == expected, f"an ACL of 101 grants was answered {got!r}, expected {expected!r}"
Issue-Key: s3.object-acl-with-101-grants-rejected-and-100-kept|run#16|AssertionError|assert code_msg == (
Issue-Key: s3.put-bucket-acl-with-101-grants-rejected|run#15|AssertionError|assert got == _EXPECTED, f"{_CEILING + 1} grants: expected {_EXPECTED!r}, got {got!r}"
Issue-Key: s3.put-object-acl-over-100-grants-rejected|run#17|AssertionError|assert got == _REFUSAL, f"a {_MAX_GRANTS + 1}-grant ACL: expected {_REFUSAL!r}, got {got!r}"
Issue-Key: s3.put-object-acl-policy-without-owner-rejected|_err#13|AssertionError|raise AssertionError(f"PutObjectAcl without an Owner was accepted: {out!r}")
Issue-Key: s3.put-object-acl-unknown-permission-value-rejected|run#14|AssertionError|assert got == _MALFORMED, f"a grant of permission READ_WRITE should be refused as {_MALFORMED!r}; got {got!r}"
Issue-Key: s3.access-log-target-grant-malformed-canonical-id-rejected|_refusal#11|AssertionError|raise AssertionError(f"the request was expected to be refused but succeeded: {answer!r}")
Issue-Key: s3.access-log-target-grant-unknown-group-uri-rejected|run#11|AssertionError|assert refused == _REFUSED, f"an unknown group URI must be refused {_REFUSED!r}; got {refused!r}"
Issue-Commit: 5fadb113d3382ef5635d224aef655ee04999ac19

# s3: ACL validation diverges — grant-count message, missing Owner accepted, unknown permission mapped to MalformedXML, log-target grantees unchecked

> _Note: this issue was identified against the code base at commit `5fadb113d3382ef5635d224aef655ee04999ac19`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutBucketAcl

## Description
Three net-new root causes in ACL validation.

Cause 1 of 3: an ACL past 100 grants is refused with invented prose.
AWS: an AccessControlPolicy carrying more than 100 grants is refused 400 MalformedACLError with 'The XML you provided was not well-formed or did not validate against our published schema' (fixed text; the limit is the rule, not part of the message), and the previously stored 100-grant ACL is kept.
Emulator: answers MalformedACLError with 'the access control list carries 101 grants, more than the 100 grants one ACL may hold' — its own sentence, with the count interpolated.
Why: a client matching S3's documented MalformedACLError message does not recognise the refusal; the message also states a limit AWS never puts on the wire.
Fix: the grant-count check's message in the shared ACL validation used by PutBucketAcl/PutObjectAcl (and the ACL body of CreateBucket/PutObject).
Traces: s3.bucket-acl-with-101-grants-rejected-and-100-kept, s3.object-acl-with-101-grants-rejected-and-100-kept, s3.put-bucket-acl-with-101-grants-rejected, s3.put-object-acl-over-100-grants-rejected.

Cause 2 of 3: an AccessControlPolicy with no Owner is accepted, and an unknown Permission is answered MalformedXML.
AWS: PutObjectAcl whose policy omits Owner is refused 400 MalformedACLError and the ACL is unchanged; a Grant/Permission outside the documented set (FULL_CONTROL, WRITE, WRITE_ACP, READ, READ_ACP) is refused 400 MalformedACLError with the schema message.
Emulator: the Owner-less policy is accepted HTTP 200; the unknown permission is refused with code MalformedXML instead of MalformedACLError (message identical).
Fix: the ACL body validation and its error-code selection.
Traces: s3.put-object-acl-policy-without-owner-rejected, s3.put-object-acl-unknown-permission-value-rejected.

Cause 3 of 3: server-access-logging target grants are not validated.
AWS: PutBucketLogging whose TargetGrants name a malformed canonical user id is refused 400 (InvalidArgument/MalformedACLError) and logging is not configured; a Grantee URI outside the three predefined group URIs is refused 400 InvalidArgument 'Invalid group uri'.
Emulator: the malformed canonical id is accepted (HTTP 200, empty body); the unknown group URI is refused InvalidArgument but with the emulator's own enumeration message 'Grant.Grantee.URI must be one of the predefined group URIs [...], got "..."'.
Fix: the PutBucketLogging handler's TargetGrants validation and its messages.
Traces: s3.access-log-target-grant-malformed-canonical-id-rejected, s3.access-log-target-grant-unknown-group-uri-rejected.

## Evidence
101-grant ACL: got ('MalformedACLError', 'the access control list carries 101 grants, more than the 100 grants one ACL may hold'), expected ('MalformedACLError', 'The XML you provided was not well-formed or did not validate against our published schema').
PutObjectAcl without an Owner: accepted, HTTP 200.
PutObjectAcl with Permission READ_WRITE: got ('MalformedXML', 'The XML you provided ...'), expected code MalformedACLError.
PutBucketLogging with a malformed canonical grantee id: accepted, HTTP 200.
PutBucketLogging with URI .../groups/s3/ArchiveReaders: got InvalidArgument 'Grant.Grantee.URI must be one of the predefined group URIs ["http://acs.amazonaws.com/groups/global/AllUsers", "http://acs.amazonaws.com/groups/global/AuthenticatedUsers", "http://acs.amazonaws.com/groups/s3/LogDelivery"], got "http://acs.amazonaws.com/groups/s3/ArchiveReaders"', expected InvalidArgument 'Invalid group uri'.

## Steps to Reproduce
1. PutBucketAcl (then PutObjectAcl) with an AccessControlPolicy of 101 grants and read code/message.
2. PutObjectAcl with a policy that omits Owner.
3. PutObjectAcl with Grant/Permission READ_WRITE.
4. PutBucketLogging with TargetGrants naming a canonical id that is not 64 hex characters.
5. PutBucketLogging with a Grantee URI of http://acs.amazonaws.com/groups/s3/ArchiveReaders.
