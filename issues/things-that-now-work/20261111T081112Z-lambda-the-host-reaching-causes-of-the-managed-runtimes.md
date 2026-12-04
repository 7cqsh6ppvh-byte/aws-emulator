Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.nodejs-child-process-exec-sync lambda.nodejs-native-addon-from-npm-loads lambda.nodejs-package-json-dependency-tree-imports lambda.nodejs-package-json-esm-dependency-with-exports lambda.nodejs-package-json-lodash-and-dayjs lambda.python-ctypes-loads-libc lambda.python-ssl-default-context-verifies
Issue-Key: lambda.nodejs-child-process-exec-sync|_invoke_ok#3|AssertionError|assert err is None, f"the function failed: {err!r} {out!r}"
Issue-Key: lambda.nodejs-native-addon-from-npm-loads|_npm_package#2|Timeout|r = subprocess.run(
Issue-Key: lambda.nodejs-package-json-dependency-tree-imports|_npm_package#2|Timeout|r = subprocess.run(
Issue-Key: lambda.nodejs-package-json-esm-dependency-with-exports|_npm_package#2|Timeout|r = subprocess.run(
Issue-Key: lambda.nodejs-package-json-lodash-and-dayjs|_npm_package#2|Timeout|r = subprocess.run(
Issue-Key: lambda.python-ctypes-loads-libc|_invoke_ok#3|AssertionError|assert err is None, f"the function failed: {err!r} {out!r}"
Issue-Key: lambda.python-ssl-default-context-verifies|_invoke_ok#3|AssertionError|assert err is None, f"the function failed: {err!r} {out!r}"
Issue-Commit: f4372f081be041f1c06808452ec2531466fafcb7

# Lambda: the host-reaching causes of the managed runtimes

> _Split out of `issues/things-that-now-work/20261111T081112Z-lambda-the-python-execution-environment-and-the-npm-bundle-path.md`, whose compression and thread-pool causes were fixed there. This report carried the three causes that remained. The one of them that is reachable from the emulator at all — a Node handler starting a child process — is now served, and the two that are not are recorded below with the blocker each stands on, so a later reader does not re-derive them from scratch._

## Operation
Invoke

## Resolution

Cause 1 of 3 — a Node handler cannot start a child process: **FIXED**. A managed runtime's
execution environment is an ordinary POSIX sandbox, so an entry point of the node runtime's
`child_process` module now RUNS one program of that environment and reports what it came to —
its exit status, both streams and the files it left on the writable storage — through that
entry point's own channel, and a program the environment does not have, or one this emulator
has no engine for, still starts no child and is reported as node reports a spawn that did not
start. The program is performed by the ONE bounded in-process POSIX shell session this
workspace performs caller-supplied shell programs with, which is the same seam the Python half
of the capability already drove
(`services/service-com-amazonaws-lambda-awsgirapiservice/src/state/execution/guest_child_process.rs`,
reached from `src/state/execution/node/core_modules/child_process.rs` through the `__hostChild`
seam `install_host` now installs). The child runs over this environment's own filesystem — the
read-only task and layer mounts and the writable `/tmp` — and what it wrote under `/tmp` is a
file the handler reads afterwards. Asserted end to end in
`tests/all/node_child_process_module.rs`, and the recorded check
`lambda.nodejs-child-process-exec-sync` passes.

Cause 2 of 3 — a Node package whose deployment bundle carries an npm dependency tree:
**BLOCKED, outside the emulator**. The replay key of each of the four checks is
`_npm_package#2|Timeout|r = subprocess.run(`: the whole 60 s budget is spent inside the CHECK's
own package-building helper, which runs npm in a subprocess on the harness host, before any
request reaches the emulator. No emulator-side change moves them, and nothing emulator-side is
refused for them. What their emulator-side half exercises is implemented and asserted on a
bundle built in-process (`tests/all/node_runtime_module_surface.rs`,
`a_bare_specifier_resolves_through_the_packages_exports_map`): a `node_modules` tree in the
deployment package, a dependency's `exports` map, and the `import` condition of a dual-published
entry point all resolve. Anyone picking these up has to establish first whether the harness can
build those packages in this environment. The remaining half of one of them, loading a native
addon (`.node`), is the host shared-library load of cause 3.

Cause 3 of 3 — `ctypes` loading the host's libc, and the `ssl` module's own names:
**the `ssl` half is served, the `ctypes` half is BLOCKED on containment**.
`lambda.python-ssl-default-context-verifies` passes. What remains is
`ctypes.CDLL("libc.so.6")`: `src/state/execution/python.rs` registers the interpreter's native
modules as an ALLOW-LIST from which `_ctypes` is deliberately absent, and the engine is taken
with `default-features = false`, so the extension is not compiled into the build at all.
Serving it would mean a host shared-library load and calls into the developer's own C library
from guest-controlled input — the containment this runtime exists to keep — and a `ctypes` that
answered without one would be a claim about a library nothing loaded. It is left reporting
`Runtime.ImportModuleError` rather than answered with something synthesised.

## Evidence
Cause 1: the recorded Invoke answers `{"stdout": "42"}` for a handler calling
`child_process.execSync("echo $((6*7))")`; the emulator answered
`{'error': 'Error', 'message': 'spawnSync /bin/sh ENOSYS'}` and now answers the shell's own
output.
Cause 2: expected a served invoke; got 'Check timed out after 60.0s' for all four, at the
check's own `_npm_package` helper (`subprocess.run`).
Cause 3: expected the module to import; got errorType 'Runtime.ImportModuleError' with
"Unable to import module 'index': No module named '_ctypes'". The `ssl` half expected
`ssl.OPENSSL_VERSION` and is now answered.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the behavioral suite.
2. Cause 1: CreateFunction with Runtime=nodejs22.x and a handler that calls
   `child_process.execSync`, then Invoke it — the shell's stdout is the answer.
3. Cause 2: run the four npm-bundle checks and observe where their 60 s budget is spent.
4. Cause 3: CreateFunction with Runtime=python3.12 and a handler that imports ctypes, then
   Invoke it.
5. Re-replay exactly the check ids in trace_ids to confirm.
