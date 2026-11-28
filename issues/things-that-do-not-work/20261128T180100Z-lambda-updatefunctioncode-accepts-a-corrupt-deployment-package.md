Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.update-function-code-corrupt-zip-rejected-previous-code-keeps-running
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.update-function-code-corrupt-zip-rejected-previous-code-keeps-running|_error#13|AssertionError|raise AssertionError(f"expected the call to be refused, but it succeeded: {str(result)[:400]}")
Issue-Commit: 76f746b5965121353b22ae227b995a601e952faf

# lambda: UpdateFunctionCode accepts inline bytes that are not a readable .zip archive

> _Filed out of `20261107T135301Z-lambda-9-net-new-root-causes-in-durable.md` (cause 9 of 9),
> whose other causes are resolved. The key above is that bundle's._

## Operation
UpdateFunctionCode

## Description
AWS: Lambda UNZIPS what a deployment stores, so inline bytes that are no readable .zip
directory are no deployment package at all; `CreateFunction` and `UpdateFunctionCode` refuse
them `InvalidParameterValueException` (400) with the message 'Could not unzip uploaded file.
Please check your file, then try to upload again.', nothing is stored, and the function keeps
running the code it had.

Emulator: `UpdateFunctionCode` with `ZipFile=b'not-a-zip'` answers HTTP 200 with a
`FunctionConfiguration` naming the new `CodeSha256`, so the corrupt artifact is adopted.

Why: a client's bad build is accepted and only discovered at invoke time, or not at all,
instead of being refused at update time with the previous code left serving.

Where it is: `crate::state::resolve_package_code`
(`services/service-com-amazonaws-lambda-awsgirapiservice/src/state/package_code.rs`) checks
the inline bytes against both published size ceilings but never checks that they are an
archive, while the S3-sourced path right beside it does
(`crate::state::s3_source::s3_package_bytes`, whose `is_a_readable_archive` answers
`COULD_NOT_UNZIP_MESSAGE` — the same sentence, already in this crate). The one-line fix is to
apply that same check to `PackageMembers::zip_file`, which covers `CreateFunction`,
`UpdateFunctionCode` and `PublishLayerVersion` at once.

What makes it more than one line: roughly fifty suites of this crate create and update
functions with arbitrary non-archive bytes and assert those calls succeed — `package_bytes(n)`
in `tests/all/function_lifecycle.rs` and a dozen other suites' own copies of it, down to
`package_bytes(1)`, plus four suites passing `"ZipFile": ""`. Several of those lengths cannot
be a readable zip at all (the smallest readable archive is 22 bytes), so landing the check
means migrating that fixture — a helper that yields a real archive of the requested length,
and new lengths for the call sites below the floor — in the same change.

Fix: the readable-archive check on inline deployment-package bytes in
`crate::state::resolve_package_code`, with the crate's package fixture migrated to real
archives.

## Evidence
'expected the call to be refused, but it succeeded: {ResponseMetadata: {HTTPStatusCode: 200},
FunctionName: sim2real-behav-l8-corrupt-…}'.

## Steps to Reproduce
1. `CreateFunction` with a valid package, then `UpdateFunctionCode(ZipFile=b'not-a-zip')`.
2. The call returns 200 and `GetFunctionConfiguration` reports the corrupt package's digest.
