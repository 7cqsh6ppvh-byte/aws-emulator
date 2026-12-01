Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.add-permission-thirteen-digit-source-account-rejected lambda.delete-resource-policy-revision-id-over-length-rejected lambda.put-resource-policy-empty-document-rejected lambda.url-get-event-v2-carries-raw-path-query-and-lowercased-headers
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.add-permission-thirteen-digit-source-account-rejected|run#18|AssertionError|assert got == want, f"13-digit SourceAccount: expected {want!r}, got {got!r}"
Issue-Key: lambda.delete-resource-policy-revision-id-over-length-rejected|run#11|AssertionError|assert (code, message) == ("ValidationException", expected), (
Issue-Key: lambda.put-resource-policy-empty-document-rejected|run#18|AssertionError|assert got == expected, f"empty Policy: expected {expected!r}, got {got!r}"
Issue-Key: lambda.url-get-event-v2-carries-raw-path-query-and-lowercased-headers|run#23|AssertionError|assert rc["domainPrefix"] == host.split(".")[0] == rc["apiId"], (
Issue-Commit: a7302fc86f8ed40876c0c2e44018c3bfc2a7ae06

# lambda: 2 causes — a two-violation ValidationException lists the pattern clause before the length clause, and a published FunctionUrl does not carry the URL id as its leftmost host label

> _Note: this issue was identified against the code base at commit `a7302fc86f8ed40876c0c2e44018c3bfc2a7ae06`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
AddPermission

## Description
2 causes in the lambda service; both must be closed.

Cause 1 of 2: when one member breaks both its length bound and its pattern, the two clauses of the "N validation errors detected" message are emitted in the wrong order.
  AWS:      A request member that violates both of its constraints is refused HTTP 400 `ValidationException` whose message lists the LENGTH clause first and the PATTERN clause second, the two joined by "; ". The message template is: `<n> validation errors detected: Value '<rejected value>' at '<memberName>' failed to satisfy constraint: Member must have length <bound clause>; Value '<rejected value>' at '<memberName>' failed to satisfy constraint: Member must satisfy regular expression pattern: <pattern>`. Its fixed text is "validation errors detected:", "Value '", "' at '", "' failed to satisfy constraint: Member must have length ", "Member must satisfy regular expression pattern: "; the variable parts come from the request and the model: the rejected value, the lowerCamel member name, the bound, the pattern. Smithy backs each bound and pattern: AddPermission.SourceAccount -> com.amazonaws.lambda#SourceOwner @length(min 0, max 12) @pattern ^\d{12}$; DeleteResourcePolicy.RevisionId -> com.amazonaws.lambda#RevisionId @length(min 36, max 36) @pattern ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$; PutResourcePolicy.Policy -> com.amazonaws.lambda#ResourcePolicy @length(min 1, max 20480) @pattern ^[\s\S]+$.
  Emulator: the status (400), the error code (ValidationException), the violation count and both clauses are right, but the two clauses are emitted in the opposite order — pattern first, length second — on every operation that reports two violations for one member.
  Why:      The error message is part of the contract. A client, SDK test or operator that compares the refusal text against AWS's sees a different message for the same rejected input, and any parser that reads the clauses positionally reads the wrong one first.
  Fix:      The shared request-validation message builder in the lambda service — the order in which it accumulates a member's constraint violations before rendering the "N validation errors detected" sentence: length before pattern.
  Traces:   lambda.add-permission-thirteen-digit-source-account-rejected, lambda.delete-resource-policy-revision-id-over-length-rejected, lambda.put-resource-policy-empty-document-rejected.

Cause 2 of 2: the published FunctionUrl's host does not carry the function-URL id as its leftmost DNS label, so the invoke event's requestContext.domainPrefix is not that label.
  AWS:      CreateFunctionUrlConfig/GetFunctionUrlConfig return a FunctionUrl whose host's leftmost DNS label IS the function-URL id (Smithy: com.amazonaws.lambda#FunctionUrl @length(min 40, max 100)). A v2 payload delivered through that URL therefore satisfies requestContext.domainName == the URL's host, and requestContext.domainPrefix == requestContext.apiId == the leftmost label of that host == the URL id. Recorded behavior: the recording shows all three agreeing.
  Emulator: requestContext.domainName does equal the published URL's host and domainPrefix does equal apiId (both are the URL id), but the published URL's host carries no URL-id label at all — the URL is served path-based under a shared host — so domainPrefix is not the host's leftmost label and the three values cannot agree.
  Why:      A client that derives the function-URL id from the event's domainName, or that routes/authorises by the URL's subdomain, computes the wrong id; the event's requestContext is internally inconsistent with the address the request arrived on.
  Fix:      The function-URL address the lambda service publishes (CreateFunctionUrlConfig/GetFunctionUrlConfig) together with the front door that serves it: the URL id must be the leftmost label of the published host, and the v2 event's domainName/domainPrefix must be derived from that host.
  Traces:   lambda.url-get-event-v2-carries-raw-path-query-and-lowercased-headers.

## Evidence
Cause 1, AddPermission with a 13-digit SourceAccount:
  expected ('ValidationException', "2 validation errors detected: Value '1111222233334' at 'sourceAccount' failed to satisfy constraint: Member must have length less than or equal to 12; Value '1111222233334' at 'sourceAccount' failed to satisfy constraint: Member must satisfy regular expression pattern: \\d{12}")
  got      ('ValidationException', "2 validation errors detected: Value '1111222233334' at 'sourceAccount' failed to satisfy constraint: Member must satisfy regular expression pattern: \\d{12}; Value '1111222233334' at 'sourceAccount' failed to satisfy constraint: Member must have length less than or equal to 12")
Cause 1, DeleteResourcePolicy with a 37-character RevisionId:
  expected length clause ("Member must have length less than or equal to 36") first, then the UUID pattern clause
  got      the UUID pattern clause first, then the length clause
Cause 1, PutResourcePolicy with an empty Policy:
  expected ('ValidationException', "2 validation errors detected: Value '' at 'policy' failed to satisfy constraint: Member must have length greater than or equal to 1; Value '' at 'policy' failed to satisfy constraint: Member must satisfy regular expression pattern: [\\s\\S]+")
  got      the same two clauses with the pattern clause first
(The digit strings, revision text and member values above are this run's inputs filling the template; the requirement is the clause order and the clause wording, not these values.)

Cause 2, a GET through a published function URL:
  expected requestContext.domainPrefix == the leftmost DNS label of the published FunctionUrl's host == requestContext.apiId
  actual   AssertionError: domainPrefix and apiId must be the URL id, got '<url-id>'/'<url-id>' — domainPrefix and apiId are the URL id, but the published host's leftmost label is not, because the URL is published path-based under a shared host instead of as <url-id>.<...>.

## Steps to Reproduce
1. Cause 1: CreateFunction, then AddPermission with SourceAccount='1111222233334' (13 digits) and read the ValidationException message; PutResourcePolicy with Policy='' and read it; PutResourcePolicy to obtain a RevisionId, then DeleteResourcePolicy with RevisionId=<that 36-char id>+'0' and read it. In each case the pattern clause precedes the length clause where AWS puts the length clause first.
2. Cause 2: CreateFunction, CreateFunctionUrlConfig (AuthType AWS_IAM), AddPermission for the caller, then issue a signed GET to the published FunctionUrl with a path and query string and have the handler echo the event. Compare requestContext.domainName/domainPrefix/apiId against the published URL's host and its leftmost DNS label.
3. Replay the behavioral suite checks listed in trace_ids.
