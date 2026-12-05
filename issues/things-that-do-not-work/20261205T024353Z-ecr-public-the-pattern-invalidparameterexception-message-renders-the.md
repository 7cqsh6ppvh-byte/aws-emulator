Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: ecr-public.create-repository-invalid-name
Issue-Shape-Id: com.amazonaws.ecrpublic#SpencerFrontendService
Issue-Key: ecr-public.create-repository-invalid-name|run#7|AssertionError|assert error.get("Message") == bad_name_message, f"CreateRepository message: {error.get('Message')!r}"
Issue-Commit: 690f58edf65f95da08a4cb9eeda0cddac3492761

# ECR Public: the @pattern InvalidParameterException message renders the model's escaped '\/' instead of AWS's plain '/' in the repositoryName pattern

> _Note: this issue was identified against the code base at commit `690f58edf65f95da08a4cb9eeda0cddac3492761`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateRepository

## Description
Behavioral replay of simparity-behavioral-aws-v1 against this checkout: 89/92 passed (96.7%), bootstrap_signal false, emulator serving. ecr-public is bootstrapped (service crate service-com-amazonaws-ecrpublic-spencerfrontendservice is in the bootstrapped set; only partnercentralanalytics is pending), so this is a fidelity defect and not a bootstrap gap. Of the three ecr-public failures, two are marked OWNED by an open issue (ecr-public.complete-layer-upload-not-found -> 20261029T173115Z-ecr-public-the-pattern-constraint-invalidparameterexception-message-omits.md; ecr-public.registry-catalog-display-name-round-trip-and-limit -> 20261029T104628Z-ecr-public-putregistrycatalogdata-still-refuses-the-suite-s.md) and are skipped. Exactly ONE net-new root cause survives and is filed here; a fixer must close 1 cause.

=== Cause 1 of 1: the pattern body interpolated into the InvalidParameterException message keeps the Smithy source's backslash-escaped forward slash ===

AWS: Smithy com.amazonaws.ecrpublic#RepositoryName is a string with @length min 2 max 205 and @pattern "^[a-z0-9]+((\\.|_|__|-+)[a-z0-9]+)*(\\/[a-z0-9]+((\\.|_|__|-+)[a-z0-9]+)*)*$"; CreateRepository and DescribeRepositories both model InvalidParameterException (errorKind client, httpError 400, doc "The specified parameter is invalid. Review the available parameters for the API request."). A repositoryName that violates that pattern is refused by input validation before any repository lookup or creation, with HTTP 400, error code InvalidParameterException and the message template
  "Invalid parameter at '<member>' failed to satisfy constraint: 'must satisfy regular expression '<pattern>''"
Its FIXED text is "Invalid parameter at '", "' failed to satisfy constraint: 'must satisfy regular expression '" and the closing "''". Its VARIABLE parts are (a) <member>, the offending input member's path taken from the request, and (b) <pattern>, that member's modelled @pattern rendered WITHOUT the ^ and $ anchors AND with the forward slash written plainly as "/" — i.e. "[a-z0-9]+((\\.|_|__|-+)[a-z0-9]+)*(/[a-z0-9]+((\\.|_|__|-+)[a-z0-9]+)*)*" for repositoryName. The recorded behavior (this check) shows the escape "\\." preserved for the literal dot but the slash NOT escaped. The template and that rendering rule are the requirement; the particular malformed name a run happens to send is not.

Emulator: HTTP status 400 and error code InvalidParameterException are both CORRECT, and the member path and the rest of the pattern body are correct — only the pattern rendering diverges. The emulator emits
  "Invalid parameter at 'repositoryName' failed to satisfy constraint: 'must satisfy regular expression '[a-z0-9]+((\\.|_|__|-+)[a-z0-9]+)*(\\/[a-z0-9]+((\\.|_|__|-+)[a-z0-9]+)*)*''"
i.e. it copies the Smithy pattern string verbatim after stripping the anchors, leaving the regex-escaped "\\/" where AWS emits the bare "/". Hypothesis: the validation layer substitutes the model's pattern literal into the message with no normalization beyond anchor removal.

Why: this message is the only place the service states which member and which syntactic rule failed. A client, CLI wrapper or conformance suite that extracts the constraint clause and compiles or displays the pattern gets a different string than AWS returns, so exact-match assertions fail and anything echoing the pattern to a user shows a spurious backslash. Because the check aborts on this assertion, the remaining legs of the same behavior are left UNVERIFIED by this replay and should be confirmed once this cause is fixed: DescribeRepositories(repositoryNames=[<bad name>]) must also answer 400 InvalidParameterException with the identical message (NOT RepositoryNotFoundException, because syntax is validated before lookup), the invalid name must never appear in a full paginated DescribeRepositories listing, and the well-formed positive-control repository must be created and listed.

Fix: the shared modelled-@pattern -> InvalidParameterException rendering in the ecr-public input-validation layer that sits in front of the operation handlers (the same path that produces the CreateRepository/DescribeRepositories refusals) must normalize the pattern it interpolates — strip the ^/$ anchors and un-escape the forward slash — rather than echoing the model literal. Related but DISTINCT and NOT covering this check: the open issue 20261029T173115Z-ecr-public-the-pattern-constraint-invalidparameterexception-message-omits.md and cause 1 of the open wire issue 20261127T122205Z-ecr-public-uploadlayerpart-error-bodies-diverge-unenforced-region.md both report the surrounding rule-clause WORDING on uploadId; neither carries this check's replay key nor the slash-escaping defect, so if that validation layer is reworked wholesale this check must be re-replayed to confirm this cause closes with it.

Traces: ecr-public.create-repository-invalid-name (GROUP overly-permissive; tags axis:rejection, cap:c1, concern:negative-classes, plane:control).

## Evidence
Replay: simparity-behavioral-aws-v1. Total 89/92 passed (96.7%); Mismatched 2 | Errored 1 | Skipped 0 | Unloadable 0. Per-service: ecr-public 88/91 (97%) 3 failed; ecr-public__iam 1/1 OK. Two of the three ecr-public failures carry an "OWNED by" marker and are excluded; no failure was marked ALREADY FILED.

Cause 1 — [mismatch] ecr-public.create-repository-invalid-name. The check calls CreateRepository(repositoryName="Invalid_Name!!<unique suffix>") — a name that violates the modelled @pattern (uppercase letters and '!'). Error.Code is InvalidParameterException as required, so the refusal class and the 400 status are right. The assertion at check_ecr_public_create_repository_invalid_name.py line 52 fails on the message only:
  expected: Invalid parameter at 'repositoryName' failed to satisfy constraint: 'must satisfy regular expression '[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*(/[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*)*''
  observed: Invalid parameter at 'repositoryName' failed to satisfy constraint: 'must satisfy regular expression '[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*(\/[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*)*''
  harness: AssertionError: CreateRepository message: "Invalid parameter at 'repositoryName' failed to satisfy constraint: 'must satisfy regular expression '[a-z0-9]+((\\.|_|__|-+)[a-z0-9]+)*(\\/[a-z0-9]+((\\.|_|__|-+)[a-z0-9]+)*)*''" (the doubled backslashes are Python repr escaping of the single literal backslashes)
The two strings differ in exactly one position: the emulator writes "(\/" where AWS writes "(/". Everything else — the "Invalid parameter at '<member>' failed to satisfy constraint: 'must satisfy regular expression '...''" fixed text, the member path repositoryName, the anchor stripping, and the "\." escapes inside the alternation — agrees.

Model corroboration (smithy_query on services/service-com-amazonaws-ecrpublic-spencerfrontendservice/smithy-model/com-amazonaws-ecrpublic-spencerfrontendservice.json): shape com.amazonaws.ecrpublic#RepositoryName = string, length {min 2, max 205}, pattern "^[a-z0-9]+((\\.|_|__|-+)[a-z0-9]+)*(\\/[a-z0-9]+((\\.|_|__|-+)[a-z0-9]+)*)*$" — the model source carries the escaped slash the emulator is leaking. shape com.amazonaws.ecrpublic#InvalidParameterException = structure, errorKind client, httpError 400 (defaulted), member message -> ExceptionMessage.

Because the check aborts at line 52, these later legs of the same check were never exercised and their fidelity is unknown from this run: (a) DescribeRepositories(repositoryNames=[<bad name>]) expecting the same 400 InvalidParameterException and the same message; (b) the full paginated DescribeRepositories listing asserting the bad name was never created; (c) the positive control CreateRepository with a well-formed name succeeding and appearing in that listing.

## Steps to Reproduce
1. Clone this checkout, build and boot the emulator, and replay the simparity-behavioral-aws-v1 ecr-public suite (run_behavioral_suite).
2. Replay ecr-public.create-repository-invalid-name.
3. Cause 1: call CreateRepository(repositoryName="Invalid_Name!!<any unique suffix>") — a name that violates the modelled @pattern on com.amazonaws.ecrpublic#RepositoryName. Assert HTTP 400 with Error.Code InvalidParameterException (the emulator already satisfies this) AND Error.Message exactly "Invalid parameter at 'repositoryName' failed to satisfy constraint: 'must satisfy regular expression '[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*(/[a-z0-9]+((\.|_|__|-+)[a-z0-9]+)*)*''" — note the single unescaped forward slash. The emulator instead emits "(\/" at that position, copying the Smithy pattern literal.
4. Confirm the fix is in the shared rendering and generalizes: send another ecr-public request whose violated @pattern also contains a slash (e.g. DescribeRepositories with the same malformed repositoryName) and verify the identical normalized pattern text is produced, with the member path taken from the request and no request value interpolated into the rule clause.
5. Verify the legs this cause masked now run: DescribeRepositories(repositoryNames=[<the same bad name>]) must answer 400 InvalidParameterException with that same message (NOT RepositoryNotFoundException), the bad name must be absent from a full paginated DescribeRepositories listing, and a well-formed control name must be created and present in that listing.
6. Regression guard: valid repository names must keep being accepted — CreateRepository/DescribeRepositories/DeleteRepository on a well-formed name must still succeed, so the pattern-message change must not alter which names are refused.
7. Re-replay ecr-public.create-repository-invalid-name and confirm it passes.
