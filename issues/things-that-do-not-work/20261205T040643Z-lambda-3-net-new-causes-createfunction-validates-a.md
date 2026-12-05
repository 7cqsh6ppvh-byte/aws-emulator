Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.image-config-working-directory-length-limit-rejected lambda.python-ctypes-loads-libc lambda.nodejs-native-addon-from-npm-loads lambda.nodejs-package-json-dependency-tree-imports lambda.nodejs-package-json-esm-dependency-with-exports lambda.nodejs-package-json-lodash-and-dayjs
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.image-config-working-directory-length-limit-rejected|expect_error#9|AssertionError|assert got_message == message, f"unexpected message {got_message!r}"
Issue-Key: lambda.python-ctypes-loads-libc|_invoke_ok#3|AssertionError|assert err is None, f"the function failed: {err!r} {out!r}"
Issue-Key: lambda.nodejs-native-addon-from-npm-loads|_npm_package#2|Timeout|r = subprocess.run(
Issue-Key: lambda.nodejs-package-json-dependency-tree-imports|_npm_package#2|Timeout|r = subprocess.run(
Issue-Key: lambda.nodejs-package-json-esm-dependency-with-exports|_npm_package#2|Timeout|r = subprocess.run(
Issue-Key: lambda.nodejs-package-json-lodash-and-dayjs|_npm_package#2|Timeout|r = subprocess.run(
Issue-Commit: 12a0a623d0e1f74b70fcd2cdc644fa4e930b97b9

# lambda: 3 net-new causes — CreateFunction validates a container ImageUri before the execution role, the python3.12 runtime has no _ctypes module, and a nodejs22.x package carrying an npm-installed node_modules tree never reaches a verdict

> _Note: this issue was identified against the code base at commit `12a0a623d0e1f74b70fcd2cdc644fa4e930b97b9`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFunction

## Description
Three independent root causes in the lambda service, bundled as one work item. All three must be closed before submitting.

Cause 1 of 3: CreateFunction with PackageType=Image checks the container image's existence before it checks that the execution role is assumable, so the wrong refusal is served.
AWS: CreateFunction's refusals for an Image-packaged function are ordered so that the per-member schema checks run first, then the execution-role check, and only then any resource lookup of the image. Smithy: ImageConfig.WorkingDirectory targets com.amazonaws.lambda#WorkingDirectory with @length min 0 / max 1000; error InvalidParameterValueException. With ImageConfig.WorkingDirectory one character over that bound AWS answers ValidationException with the standard envelope "1 validation error detected: Value '<the supplied value>' at 'imageConfig.workingDirectory' failed to satisfy constraint: Member must have length less than or equal to 1000" — fixed text, with the value and the member path taken from the request — and the emulator gets this one right. At exactly the 1000-character bound the schema check no longer fires and, with both a nonexistent image and a nonexistent role in the request, AWS refuses on the role: InvalidParameterValueException with the fixed message "The role defined for the function cannot be assumed by Lambda." (no variable part).
Emulator: the at-limit call is refused InvalidParameterValueException with "Source image <ImageUri> does not exist. Provide a valid source image." — the image-existence refusal, whose variable part is the ImageUri from the request. The role is never reached, so the recorded ordering is inverted.
Why: a client cannot tell which input is at fault. Deployment tooling that creates an Image function with a freshly created role retries on "cannot be assumed" (the IAM propagation window) but treats "Source image ... does not exist" as a permanent packaging error, so it aborts the deploy instead of retrying; and a caller probing an input bound gets a refusal naming an unrelated member.
Fix: the CreateFunction handler's validation ordering for PackageType=Image — the execution-role assumability check must run before the image lookup.
Traces: lambda.image-config-working-directory-length-limit-rejected.

Cause 2 of 3: the python3.12 managed runtime image has no _ctypes extension module, so `import ctypes` fails at init.
AWS: the python3.12 runtime ships the complete CPython 3.12 standard library, in which ctypes is a built-in module backed by the _ctypes extension; `ctypes.CDLL(None)` opens the process's own symbols and libc functions such as strlen are callable through it (Python 3.12 library reference, cited by the check). The Smithy model says nothing about runtime contents: recorded behavior only. On AWS the invoke returns 200 with no FunctionError and the handler's result.
Emulator: the invoke answers with FunctionError 'Unhandled' and the payload {"errorMessage": "Unable to import module 'index': No module named '_ctypes'", "errorType": "Runtime.ImportModuleError", "requestId": "", "stackTrace": []} — the handler module never imports.
Why: every Python handler that touches ctypes directly, or that imports any library which does (cffi-based crypto, many native bindings, parts of the standard library), fails at init with Runtime.ImportModuleError on the emulator while working on AWS, so the defect is invisible until the function runs.
Fix: the python3.12 runtime image/sandbox used by the Invoke path — the interpreter must carry the full stdlib including the _ctypes extension module.
Traces: lambda.python-ctypes-loads-libc.

Cause 3 of 3: a nodejs22.x function whose deployment package carries an npm-installed node_modules tree never produces a verdict — the create/invoke path hangs until the check's budget ends.
AWS: a Node.js deployment package's node_modules tree is extracted under /var/task and `require` resolves from it, including a package's "exports" map, an ESM dependency, a pure-JS dependency tree and a prebuilt N-API .node addon, which loads and runs (AWS docs: lambda/latest/dg/nodejs-package.html). CreateFunction returns, the function reaches Active, and one RequestResponse invoke answers the handler's result. The model states nothing about package layout: recorded behavior only.
Emulator: none of the four checks in this family reaches any assertion — each ends with "Check timed out after 60.0s", so no CreateFunction/Invoke verdict is produced for a package with a real node_modules tree. The equivalent Python families (requirements.txt-installed dependency trees) are already owned by 20261123T174035Z-lambda-the-emulator-serves-no-address-for-the.md; that issue does not carry these four replay keys, so it does not cover them.
Why: the single most common way customers ship Node.js functions — `npm install` into the package — has no observable behavior on the emulator: a client gets neither a function that answers nor a refusal it can act on.
Fix: the Invoke path's nodejs22.x runtime/sandbox and the deployment-package extraction that must make /var/task/node_modules resolvable (and whatever in that path blocks to the budget).
Traces: lambda.nodejs-native-addon-from-npm-loads, lambda.nodejs-package-json-dependency-tree-imports, lambda.nodejs-package-json-esm-dependency-with-exports, lambda.nodejs-package-json-lodash-and-dayjs.

## Evidence
Cause 1 — CreateFunction (PackageType=Image, nonexistent ImageUri, nonexistent Role, ImageConfig.WorkingDirectory of exactly 1000 chars):
  Expected: InvalidParameterValueException / "The role defined for the function cannot be assumed by Lambda."
  Actual:   InvalidParameterValueException / "Source image <account>.dkr.ecr.<region>.amazonaws.com/sim2real-nonexistent@sha256:<64 zeros> does not exist. Provide a valid source image."
  (the companion call one character over the bound correctly answers ValidationException "1 validation error detected: Value '<value>' at 'imageConfig.workingDirectory' failed to satisfy constraint: Member must have length less than or equal to 1000", so only the ordering diverges; the ImageUri/account/region above are this run's values filling the template, not requirements.)

Cause 2 — Invoke of a python3.12 handler whose module does `import ctypes`:
  Expected: FunctionError absent, payload {"strlen": 5} for ctypes.CDLL(None).strlen(b"hello").
  Actual:   FunctionError 'Unhandled', payload {"errorMessage": "Unable to import module 'index': No module named '_ctypes'", "errorType": "Runtime.ImportModuleError", "requestId": "", "stackTrace": []}.

Cause 3 — CreateFunction + Invoke of a nodejs22.x x86_64 package with an npm-installed node_modules tree:
  Expected: the function reaches Active and one invoke answers the handler's result (for the addon case, require.cache lists /var/task/node_modules/@node-rs/crc32-linux-x64-gnu/crc32.linux-x64-gnu.node and crc32('123456789') is 0xCBF43926, crc32c 0xE3069283).
  Actual:   "Check timed out after 60.0s" for all four checks — no response, no refusal, no assertion reached.

## Steps to Reproduce
Cause 1:
1. CreateFunction with PackageType="Image", Code={"ImageUri": "<account>.dkr.ecr.<region>.amazonaws.com/does-not-exist@sha256:<64 zeros>"}, Role="arn:aws:iam::<account>:role/does-not-exist", ImageConfig={"WorkingDirectory": "/" + "a"*1000} (1001 chars). Observe ValidationException naming imageConfig.workingDirectory — correct.
2. Repeat with ImageConfig.WorkingDirectory = "/" + "a"*999 (exactly 1000 chars). AWS answers InvalidParameterValueException "The role defined for the function cannot be assumed by Lambda."; the emulator answers InvalidParameterValueException "Source image ... does not exist. Provide a valid source image."

Cause 2:
1. Create a role trusting lambda.amazonaws.com; CreateFunction Runtime="python3.12", Handler="index.handler", with index.py: `import ctypes` then a handler doing `libc = ctypes.CDLL(None); libc.strlen.argtypes=[ctypes.c_char_p]; libc.strlen.restype=ctypes.c_size_t; return {"strlen": libc.strlen(event["text"].encode())}`.
2. Wait for State Active, then Invoke RequestResponse with {"text": "hello"}. Expect {"strlen": 5}; observe FunctionError 'Unhandled' with Runtime.ImportModuleError "No module named '_ctypes'".

Cause 3:
1. In a temp dir, `npm install --omit=dev --no-audit --no-fund --ignore-scripts` a pinned dependency set (e.g. lodash+dayjs, an ESM package with an "exports" map, a dependency tree, or @node-rs/crc32 with --os=linux --cpu=x64 --libc=glibc) and zip index.js + package.json + node_modules.
2. CreateFunction Runtime="nodejs22.x", Architectures=["x86_64"], Handler="index.handler", Code={"ZipFile": <zip>}; wait for Active; Invoke RequestResponse with {}.
3. On AWS the handler's `require(...)` resolves from /var/task/node_modules and the invoke answers; on the emulator the check reaches its 60 s budget with no verdict.
