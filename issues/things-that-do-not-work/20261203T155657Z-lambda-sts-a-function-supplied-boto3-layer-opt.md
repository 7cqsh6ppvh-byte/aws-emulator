Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__sts.lambda-layer-boto3-shadows-the-runtime-sdk-and-reaches-sts-by-default lambda__sts.lambda-vendored-boto3-in-the-zip-reaches-sts-by-default-endpoint-resolution
Issue-Key: lambda__sts.lambda-layer-boto3-shadows-the-runtime-sdk-and-reaches-sts-by-default|run#11|AssertionError|assert got["boto3_version"] == boto3.__version__, (
Issue-Key: lambda__sts.lambda-vendored-boto3-in-the-zip-reaches-sts-by-default-endpoint-resolution|run#9|AssertionError|assert got["boto3_version"] == boto3.__version__, (
Issue-Commit: a258c8a07b820c5fe33b23fe1f39aafdc538887e

# lambda__sts: a function-supplied boto3 (layer /opt/python or vendored in the zip) is announced at its own path but is not the module that runs — the handler reports boto3.__version__ '1.0.0'

> _Note: this issue was identified against the code base at commit `a258c8a07b820c5fe33b23fe1f39aafdc538887e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Invoke

## Description
One net-new root cause in the lambda__sts surface.

Cause 1 of 1: the python runtime behind Invoke does not execute the boto3 the deployment package (or the layer) actually contains. The handler's `import boto3` reports the expected package path, but the module's `__version__` is '1.0.0' — a version no released boto3 carries — instead of the version held by the copy that was shipped. Failing checks: lambda__sts.lambda-layer-boto3-shadows-the-runtime-sdk-and-reaches-sts-by-default, lambda__sts.lambda-vendored-boto3-in-the-zip-reaches-sts-by-default-endpoint-resolution.

AWS: Smithy (lambda): Invoke POST /2015-03-31/functions/{FunctionName}/invocations answers 200 with the handler's document as the httpPayload member `Payload` and no `X-Amz-Function-Error` header; PublishLayerVersion POST /2018-10-31/layers/{LayerName}/versions (201) takes the layer content whose `python/` tree the runtime mounts on `/opt`. Recorded behavior only for the runtime's module resolution: a managed python runtime extracts the deployment package to `/var/task` and each layer to `/opt`, with `/opt/python` ahead of the runtime's own bundled SDK on `sys.path`, so `import boto3` binds the copy the customer shipped — `boto3.__file__` is `/var/task/boto3/__init__.py` when vendored in the zip and `/opt/python/boto3/__init__.py` when delivered in a layer, `botocore.__file__` likewise, and `boto3.__version__` is the version string written in THAT copy's `boto3/__init__.py`. The requirement is the identity between the shipped copy and the running module: whatever version the package holds is the version the handler reports. The particular number is not part of the requirement — it is whatever the caller packaged.

Emulator: Invoke answers 200 with no FunctionError, and the payload's `boto3_file`/`botocore_file` do carry the expected package paths (`/opt/python/boto3/__init__.py` for the layer case, `/var/task/boto3/__init__.py` for the zip case — both of those assertions pass), but `boto3_version` comes back as `'1.0.0'` while the copy packaged into the layer and into the zip is the runner's own boto3 (1.43.125 in this run). Replay details, verbatim: `AssertionError: the layer's boto3 is '1.43.125', the function reported '1.0.0'` and `AssertionError: the packaged boto3 is '1.43.125', the function reported '1.0.0'`. Both delivery mechanisms behave identically, which is why they are one cause: it is the module that is substituted, not the delivery path. Hypothesis: the runtime satisfies `import boto3`/`import botocore` from an emulator-supplied SDK shim that is placed over (or ahead of) the package's own files while reporting the package path as `__file__`, so a function-supplied SDK is announced but never executed.

Why: pinning an SDK version has no effect. A layer on `/opt/python` and vendoring beside the handler are the only two supported ways for a function to control its SDK version, and both silently run something else: version-gated code, operations/parameters and client-side fixes present in the shipped copy are absent, and the handler cannot detect the substitution because `boto3.__file__` names its own file. Both checks also stop before their remaining claim — that the in-function `sts:GetCallerIdentity` answers the function's role session, `arn:<partition>:sts::<account>:assumed-role/<role-name>/<function-name>` — so the role-session identity of a function-supplied SDK call stays ungraded.

Fix: the Invoke execution path's python runtime environment — the component that materializes `/var/task` from the deployment package, mounts layer content on `/opt`, and builds the handler process's `sys.path`. An `import boto3` must resolve to and EXECUTE the module files the package/layer contains, rather than a built-in SDK stub that merely reports those paths.

Related open/closed issues that do NOT cover these checks: open issue 20261129T090000Z-lambda-a-function-supplied-sdk-cannot-verify-the-endpoint-certificate.md lists these two check ids, but its replay keys bind to an earlier failure frame (`_invoke#N|AssertionError|assert "FunctionError" not in response`) and the certificate-verification step it names is now passed — Invoke answers without FunctionError and the handler returns its document, so the replay report records no owner for these two checks. Resolved issue 20261127T121249Z-lambda-sts-a-function-supplied-boto3-cannot-import.md covered the import failing outright (`Runtime.ImportModuleError`, missing `http.client.IncompleteRead`); the import now succeeds, and this is the step after it. This is not a refusal: every call in the sequence is served 2xx.

Traces: lambda__sts.lambda-layer-boto3-shadows-the-runtime-sdk-and-reaches-sts-by-default, lambda__sts.lambda-vendored-boto3-in-the-zip-reaches-sts-by-default-endpoint-resolution.

## Evidence
Expected (both checks): Invoke 200, no `X-Amz-Function-Error`, and a payload in which `boto3_file`/`botocore_file` name the shipped copy (`/opt/python/boto3/__init__.py` + `/opt/python/botocore/__init__.py` for the layer delivery; `/var/task/boto3/__init__.py` + `/var/task/botocore/__init__.py` for the zip delivery) AND `boto3_version` equals the version string of that same shipped copy; then `arn` equals `arn:<partition>:sts::<account>:assumed-role/<role-name>/<function-name>` (and `account` equals the caller's account for the zip check).

Actual, verbatim from the replay:
[mismatch] lambda__sts.lambda-layer-boto3-shadows-the-runtime-sdk-and-reaches-sts-by-default
  File "check_lambda__sts_lambda_layer_boto3_shadows_the_runtime_sdk_and_reaches_sts_by_default.py", line 71, in run
    assert got["boto3_version"] == boto3.__version__, (
  AssertionError: the layer's boto3 is '1.43.125', the function reported '1.0.0'

[mismatch] lambda__sts.lambda-vendored-boto3-in-the-zip-reaches-sts-by-default-endpoint-resolution
  File "check_lambda__sts_lambda_vendored_boto3_in_the_zip_reaches_sts_by_default_endpoint_resolution.py", line 63, in run
    assert got["boto3_version"] == boto3.__version__, (
  AssertionError: the packaged boto3 is '1.43.125', the function reported '1.0.0'

The `__file__` assertions immediately preceding this one passed in both checks, so the imported module is reported at the package's own path while its version is the emulator's '1.0.0'. Per-run values that are NOT part of the requirement: the generated role, layer and function names, the request id, and the specific version number 1.43.125 (it is whatever boto3 the caller packaged). The requirement is that the version the handler reports is the version of the copy it shipped, and that the shipped module's code is what runs.

## Steps to Reproduce
Layer delivery:
1. PublishLayerVersion(LayerName=<name>, Content={ZipFile: <zip containing boto3/, botocore/, s3transfer/, jmespath/, dateutil/, urllib3/, six under python/>}, CompatibleRuntimes=["python3.13"]).
2. CreateRole trusting lambda.amazonaws.com (no extra policies), then CreateFunction(Runtime="python3.13", Handler="index.handler", Layers=[<LayerVersionArn>], Code={ZipFile: index.py}) where the handler is:
   import os, boto3, botocore
   def handler(event, context):
       sts = boto3.client('sts', region_name=os.environ['AWS_REGION'])
       identity = sts.get_caller_identity()
       return {'boto3_file': boto3.__file__, 'botocore_file': botocore.__file__, 'boto3_version': boto3.__version__, 'arn': identity['Arn']}
3. Wait for State=Active, then Invoke with an empty JSON payload.
4. AWS: 200, no X-Amz-Function-Error, boto3_file == "/opt/python/boto3/__init__.py" and boto3_version == the version of the boto3 inside the layer. Emulator: 200 with boto3_file == "/opt/python/boto3/__init__.py" but boto3_version == "1.0.0".

Zip delivery:
5. Same role and handler, but with boto3/botocore and their dependencies vendored at the root of the deployment package (no layer). Invoke it.
6. AWS: boto3_file == "/var/task/boto3/__init__.py" and boto3_version == the packaged version. Emulator: the path matches but boto3_version == "1.0.0".

7. Re-replay to confirm the fix: lambda__sts.lambda-layer-boto3-shadows-the-runtime-sdk-and-reaches-sts-by-default and lambda__sts.lambda-vendored-boto3-in-the-zip-reaches-sts-by-default-endpoint-resolution.
