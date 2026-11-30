Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.layers-combined-unzipped-size-over-250mb-rejected lambda.package-handler-in-subdirectory-resolves-by-slash-and-dotted-path
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.layers-combined-unzipped-size-over-250mb-rejected|run#15|AssertionError|assert msg == _LIMIT_MSG, f"the refusal must name the 262144000-byte budget; got {msg!r}"
Issue-Key: lambda.package-handler-in-subdirectory-resolves-by-slash-and-dotted-path|_invoke_ok#18|AssertionError|assert error is None, f"{fn} raised ({error}) instead of returning: {str(body)[:600]}"
Issue-Commit: b6f1029511b52322eb5682b1207f3f91ebaf0b50

# lambda: 2 causes — the layer-budget refusal message is not AWS's text, and a slash-separated Handler path is not resolved to a module file

> _Note: this issue was identified against the code base at commit `b6f1029511b52322eb5682b1207f3f91ebaf0b50`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFunction

## Description
Two net-new root causes in the Lambda service, both grounded in failing behavioral checks of this suite. 2 causes; both must be closed before submitting.

Cause 1 of 4 is not applicable — there are 2 causes. Cause 1 of 2: the refusal that reports the 250 MB combined code+layers budget carries the emulator's own wording instead of AWS's.
AWS: Smithy (services/service-com-amazonaws-lambda-awsgirapiservice): CreateFunction (POST /2015-03-31/functions, success 201) and UpdateFunctionConfiguration (PUT /2015-03-31/functions/{FunctionName}/configuration, success 200) both model InvalidParameterValueException, errorKind client, httpError 400; the layer list is CreateFunctionRequest$Layers / UpdateFunctionConfigurationRequest$Layers -> LayerList. The model states nothing about the size budget itself, so for the budget rule and its wording this is recorded behavior only: when the layers attached to a function overrun the unzipped deployment budget, AWS refuses with HTTP 400, error code InvalidParameterValueException, and the message 'Layers consume more than the available size of 262144000 bytes'. Its fixed text is 'Layers consume more than the available size of ' + <budget> + ' bytes'; the only variable part is the account/region unzipped-package budget in bytes (262144000 in the recording), which comes from the emulator's own limit state, not from the request. AWS reports no computed actual size for this class.
Emulator: the status and the error code are right — the check's code assertion passes — but the message is 'Function code combined with layers exceeds the maximum allowed size of 262144000 bytes. The actual size is 293601381 bytes.' That is different fixed text and it appends a second sentence naming a computed total (293601381 bytes in this run — a per-run value AWS never emits for this refusal).
Why: a client or tool that keys off the refusal text (CDK/SAM diagnostics, packaging tooling, retry/branching logic, conformance tests) does not recognize the layer-budget refusal and cannot distinguish it from a code-size refusal; the emulator also discloses a size figure AWS does not report.
Fix: the shared layer/code size validation behind the CreateFunction and UpdateFunctionConfiguration handlers in the lambda service crate — specifically the message builder for the layers-over-budget refusal (the error code and 400 status are already correct, only the message text must become AWS's).
Traces: lambda.layers-combined-unzipped-size-over-250mb-rejected (the same check also asserts the refused UpdateFunctionConfiguration leaves exactly the first layer attached and the refused CreateFunction creates nothing; it never reached those assertions).

Cause 2 of 2: a Handler whose module part is a slash-separated path through directories is handed to the Python import machinery verbatim, so the function never runs.
AWS: Smithy: CreateFunctionRequest$Handler / UpdateFunctionConfigurationRequest$Handler -> Handler, @length min 0 max 128, @pattern ^[^\s]+$ — the model constrains only the string, so the resolution rule is recorded behavior only. The Python managed runtime resolves the module part of the handler string as a path relative to /var/task: a dotted path ('pkg.app.handler'), a slash path to the same file ('pkg/app.handler') and a slash path through directories that contain no __init__.py ('deep/er/still/mod.handler') all import that file and run its function, and __file__ inside the handler is the extracted path (/var/task/deep/er/still/mod.py). The Handler is stored and read back verbatim.
Emulator: the dotted and single-level slash forms run, but Invoke of the function configured with Handler 'deep/er/still/mod.handler' answers FunctionError 'Unhandled' with the payload {'errorType': 'Runtime.ImportModuleError', 'errorMessage': "Unable to import module 'deep/er/still/mod': No module named 'deep'", 'requestId': '', 'stackTrace': []} — the slash path was passed through as a module name instead of being mapped to a file under the task root.
Why: any function whose handler points into a subdirectory (a very common output of zip bundlers and of monorepo layouts) cannot be invoked at all; the caller gets a runtime import error for code that is present in the package.
Fix: the Python runtime's handler-string resolution in the lambda invoke path — split the module part on '/', resolve it against the extracted task root, and import the resulting file without requiring __init__.py in the intermediate directories.
Traces: lambda.package-handler-in-subdirectory-resolves-by-slash-and-dotted-path.

Neither cause is covered by an open issue: 20261118T101500Z-lambda-a-layers-native-file-is-not-loaded-or-run-and-a-large.md concerns a layer's native file being loaded, not the size-budget refusal text, and 20261127T155721Z-lambda-logs-lambda-validation-enum-value-sets-are-listed-alphabetically.md concerns enum listing order, not handler path resolution.

## Evidence
Cause 1 — check lambda.layers-combined-unzipped-size-over-250mb-rejected, UpdateFunctionConfiguration(Layers=[two 140 MiB layer versions]):
  expected: HTTP 400, InvalidParameterValueException, message 'Layers consume more than the available size of 262144000 bytes'
  actual:   HTTP 400, InvalidParameterValueException, message 'Function code combined with layers exceeds the maximum allowed size of 262144000 bytes. The actual size is 293601381 bytes.'
  replay detail: AssertionError: the refusal must name the 262144000-byte budget; got 'Function code combined with layers exceeds the maximum allowed size of 262144000 bytes. The actual size is 293601381 bytes.'
  (the error-code assertion immediately before it passed, so only the message diverges; the same message is required of CreateFunction with both layers.)

Cause 2 — check lambda.package-handler-in-subdirectory-resolves-by-slash-and-dotted-path, python3.12 package containing pkg/__init__.py, pkg/app.py and deep/er/still/mod.py:
  expected: Invoke with Handler 'deep/er/still/mod.handler' returns {'via': 'deep', 'token': <reversed token>, 'file': '/var/task/deep/er/still/mod.py'} with no FunctionError
  actual:   FunctionError 'Unhandled', payload {'errorMessage': "Unable to import module 'deep/er/still/mod': No module named 'deep'", 'errorType': 'Runtime.ImportModuleError', 'requestId': '', 'stackTrace': []}
  replay detail: AssertionError: <function> raised (Unhandled) instead of returning: {'errorMessage': "Unable to import module 'deep/er/still/mod': No module named 'deep'", 'errorType': 'Runtime.ImportModuleError', ...}
  The dotted form 'pkg.app.handler' and the slash form 'pkg/app.handler' both passed earlier in the same check, so only the multi-level slash path through __init__-less directories fails.

## Steps to Reproduce
Cause 1:
1. PublishLayerVersion twice, each with a zip whose single entry unzips to 140 MiB (each layer alone fits the 262144000-byte budget, the two together do not), CompatibleRuntimes=['python3.12'].
2. CreateFunction (python3.12) attaching only the first layer; confirm it invokes.
3. UpdateFunctionConfiguration(FunctionName=<fn>, Layers=[first, second]).
4. Observe the error: the code is InvalidParameterValueException/400 as AWS, but the message is the emulator's 'Function code combined with layers exceeds the maximum allowed size of ... The actual size is ... bytes.' instead of AWS's 'Layers consume more than the available size of 262144000 bytes'.
5. Repeat with CreateFunction carrying both layers — AWS refuses with the same message.

Cause 2:
1. CreateFunction with Runtime='python3.12', Handler='pkg.app.handler' and a ZipFile containing pkg/__init__.py, pkg/app.py and deep/er/still/mod.py (no __init__.py under deep/).
2. Invoke — the dotted handler works.
3. UpdateFunctionConfiguration(Handler='pkg/app.handler'), wait Active, Invoke — the single-level slash handler works.
4. UpdateFunctionConfiguration(Handler='deep/er/still/mod.handler'), wait Active, Invoke.
5. Observe FunctionError 'Unhandled' with Runtime.ImportModuleError "Unable to import module 'deep/er/still/mod': No module named 'deep'" instead of the module's return value and __file__ == '/var/task/deep/er/still/mod.py'.

Replay: run the behavioral suite and re-run the two checks listed in trace_ids.
