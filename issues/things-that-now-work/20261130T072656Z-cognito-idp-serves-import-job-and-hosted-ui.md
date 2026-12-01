Issue-Source: trace-sweep-divergence
Issue-Trace: cognito-idp-create-user-import-job-name-pattern
Issue-Step: task#7
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cognito-idp-create-user-import-job-name-pattern cognito-idp-ui-customization-crud cognito-idp-ui-customization-global-and-client cognito-idp-ui-customization-lifecycle cognito-idp-ui-customization-round-trip
Issue-Shape-Id: com.amazonaws.cognitoidentityprovider#AWSCognitoIdentityProviderService
Issue-Key: cognito-idp|CreateUserImportJob|2xx->2xx|$.UserImportJob.PreSignedUrl
Issue-Key: cognito-idp|SetUICustomization|2xx->2xx|$.UICustomization.CSSUrl
Issue-Commit: ea897784f02eb69bf7d54f9423044516cc9cafdb

# cognito-idp serves import-job and hosted-UI URLs that are not in the form AWS publishes

> _Note: this issue was identified against the code base at commit `ea897784f02eb69bf7d54f9423044516cc9cafdb`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateUserImportJob

## Description
This bundle carries 2 CAUSES, both on a URL the emulator publishes in a 200 body whose FORM - not whose host - diverges from AWS.

Cause 1 of 2: CreateUserImportJob publishes a PreSignedUrl that is not a pre-signed URL.
AWS: Smithy: UserImportJobType.PreSignedUrl -> PreSignedUrlType @length 0..2048, documented as 'The pre-signed URL target for uploading the CSV file.' AWS publishes an Amazon S3 pre-signed PUT URL: an https URL whose path addresses the import bucket object and whose QUERY STRING carries the SigV4 presigning parameters (X-Amz-Algorithm, X-Amz-Credential, X-Amz-Date, X-Amz-Expires, X-Amz-SignedHeaders, X-Amz-Signature). Those parameter names are the fixed, required part of the form; the host, object key, credential scope, timestamp and signature are per-environment values.
Emulator: HTTP 200 with a PreSignedUrl of the form 'https://<serving authority>/user-import-jobs/<userPoolId>/<jobId>' - a bare path with NO query string and therefore no presigning parameters at all.
Why: the whole point of the member is that a client can PUT the CSV to it without credentials. A URL carrying no signature parameters is not acceptable to any S3-compatible target, so the documented CSV-upload step of user import cannot be performed at all, and a client that parses X-Amz-Expires to decide whether to re-create the job finds nothing to parse.
Fix: CreateUserImportJob's response serializer / the import-job state - mint a genuinely pre-signed upload URL carrying the SigV4 query parameters.
Traces: cognito-idp-create-user-import-job-name-pattern#task#7.

Cause 2 of 2: SetUICustomization substitutes a concrete CSS version where AWS returns the {{css_version}} placeholder.
AWS: Smithy: UICustomizationType.CSSUrl (ImageUrlType-adjacent URL member) alongside CSSVersion. In the SetUICustomization RESPONSE, AWS publishes the CSS URL as a TEMPLATE, leaving the literal token '{{css_version}}' in the version path segment: '<hosted-UI asset base>/<userPoolId>/<clientId>/{{css_version}}/assets/CSS/custom-css.css'. The fixed parts are the path layout and the literal '{{css_version}}' and '/assets/CSS/custom-css.css' segments; the pool id and client id come from the request.
Emulator: HTTP 200 with the '{{css_version}}' segment already substituted by a concrete generated version stamp, so the returned URL is a single pinned revision rather than the version-templated form.
Why: a client that stores the CSSUrl and substitutes the CSSVersion it reads from a later GetUICustomization (the documented way to fetch the current stylesheet) has no placeholder to substitute, so it keeps serving a stale revision after every subsequent SetUICustomization.
Fix: SetUICustomization's response serializer - emit the version segment as the literal '{{css_version}}' placeholder.
Traces: cognito-idp-ui-customization-crud#task#4 (also cognito-idp-ui-customization-global-and-client#task#4, #task#6, cognito-idp-ui-customization-lifecycle#task#5, #task#7, cognito-idp-ui-customization-round-trip#task#5).

NOTE ON SCOPE: the serving host and port in these URLs are per-environment and are NOT part of either requirement; only the presigning query parameters (Cause 1) and the '{{css_version}}' placeholder (Cause 2) are.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout. Both causes are HTTP 200 on both sides with a URL-shape divergence.

Cause 1 (representative, cognito-idp-create-user-import-job-name-pattern#task#7):
  $.UserImportJob.PreSignedUrl - the recorded value is shape-asserted as a pre-signed S3 URL; the emulator served 'https://127.0.0.1:36759/user-import-jobs/us-west-2_3f227794d/import-XXHBXDCPrJ', which carries no query string and so fails the shape assertion. (The host/port shown is this run's environment and is not the finding; the absent SigV4 query parameters are.)

Cause 2 (cognito-idp-ui-customization-crud#task#4):
  $.UICustomization.CSSUrl expected '<asset base>/us-west-2_49b0854c4/7e98fce32fe243f58746eab47d/{{css_version}}/assets/CSS/custom-css.css'
  actual   '<serving authority>/us-west-2_49b0854c4/7e98fce32fe243f58746eab47d/20261130071515/assets/CSS/custom-css.css'
  i.e. the literal '{{css_version}}' segment was replaced by a generated stamp. This cluster covers six steps across four ui-customization fixtures, all showing the same substitution.

Smithy cross-check: UserImportJobType.PreSignedUrl -> PreSignedUrlType @length 0..2048, doc 'The pre-signed URL target for uploading the CSV file.'; UICustomizationType carries both CSSUrl and CSSVersion.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from it.
2. Cause 1: replay cognito-idp-create-user-import-job-name-pattern step task#7 - CreateUserImportJob; inspect $.UserImportJob.PreSignedUrl and confirm it carries no X-Amz-Algorithm/X-Amz-Credential/X-Amz-Date/X-Amz-Expires/X-Amz-SignedHeaders/X-Amz-Signature query parameters.
3. Cause 2: replay cognito-idp-ui-customization-crud step task#4 - SetUICustomization with a CSS body; inspect $.UICustomization.CSSUrl and confirm the version path segment is a generated stamp rather than the literal '{{css_version}}' placeholder.
