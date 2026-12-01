Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp__s3.import-csv-put-without-kms-encryption-header-rejected
Issue-Key: cognito-idp__s3.import-csv-put-without-kms-encryption-header-rejected|_s3_error#20|ParseError|root = ET.fromstring(body)
Issue-Commit: 0012b9524adc8bc9b215de65d0faf27a78c82def

# cognito-idp__s3: the user-import presigned upload URL's 403 refusal body is not an S3 XML <Error> document, so SignatureDoesNotMatch cannot be read off it

> _Note: this issue was identified against the code base at commit `0012b9524adc8bc9b215de65d0faf27a78c82def`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateUserImportJob

## Description
Cause 1 of 1: the presigned import-upload endpoint refuses with the right HTTP status but serialises the refusal in a non-XML body.
AWS: the URL in CreateUserImportJob's UserImportJob.PreSignedUrl (Smithy: UserImportJobType.PreSignedUrl) signs x-amz-server-side-encryption: aws:kms. A PUT that omits that header is refused by S3 with HTTP 403 and an S3 REST error document: an XML body whose root element is <Error>, carrying <Code>SignatureDoesNotMatch</Code> and <Message>The request signature we calculated does not match the signature you provided. Check your key and signing method.</Message> — that Code and Message are fixed text with no request- or state-derived parts; the envelope's AWSAccessKeyId/StringToSign/RequestId/HostId are per-request values. The refused response carries no x-amz-server-side-encryption header, nothing is stored, and StartUserImportJob then refuses PreconditionNotMetException with "No csv file was uploaded for <job id>" (variable part: the request's JobId) while DescribeUserImportJob still reports Status 'Created'.
Emulator: the status is now 403, but the body is not XML at all — parsing it raises xml.etree.ElementTree.ParseError: not well-formed (invalid token): line 1, column 0, i.e. the very first byte is not '<' (a JSON/plain-text error body). No Code or Message can be extracted, so the refusal is uninterpretable.
Why: every S3 client (SDK or raw HTTP, as here) classifies a presigned-upload failure by parsing the XML <Error> envelope; a non-XML body makes the failure opaque — the client cannot distinguish SignatureDoesNotMatch from AccessDenied or an expired URL, and cannot surface AWS's message.
Related, not covering: open issue 20261128T150754Z-cognito-idp-s3-the-user-import-presigned-url.md describes the earlier form of this same check's failure (the header-less PUT answered HTTP 200 with an empty body). The status is now correct; this is the next divergence on the same PUT, and its replay key differs.
Fix: the error serializer of the user-import presigned-upload endpoint — refusals on that S3-style data-plane endpoint must be emitted as the S3 REST XML <Error> envelope with Code/Message (and no SSE response header on a refused PUT), not as a JSON error body.
Traces: cognito-idp__s3.import-csv-put-without-kms-encryption-header-rejected.

## Evidence
"File \"check_cognito_idp__s3_import_csv_put_without_kms_encryption_header_rejected.py\", line 104, in _s3_error / root = ET.fromstring(body) / xml.etree.ElementTree.ParseError: not well-formed (invalid token): line 1, column 0". The check had already accepted the status (`assert status == 403`) and then required _s3_error(raw) == ('SignatureDoesNotMatch', 'The request signature we calculated does not match the signature you provided. Check your key and signing method.'); the body it got is not an XML document at all.

## Steps to Reproduce
1. cognito-idp: CreateUserPool, GetCSVHeader, CreateUserImportJob(CloudWatchLogsRoleArn=<role trusting cognito-idp.amazonaws.com>).
2. PUT the CSV to UserImportJob.PreSignedUrl sending only Content-Type: text/csv (omit the signed x-amz-server-side-encryption: aws:kms header).
3. Read the 403 response body: AWS returns <Error><Code>SignatureDoesNotMatch</Code><Message>The request signature we calculated does not match the signature you provided. Check your key and signing method.</Message>...</Error>; the emulator returns a body that is not XML.
Replay cognito-idp__s3.import-csv-put-without-kms-encryption-header-rejected.
