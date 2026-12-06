Issue-Source: trace-sweep-divergence
Issue-Trace: delete-function-url-config-digit-only-qualifier-refused
Issue-Step: task#9
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: delete-function-url-config-digit-only-qualifier-refused function-url-update-cors-method-six-characters-kept-seven-refused lambda-create-function-url-config-auth-type-enum lambda-delete-function-url-config-partial-arn-name-length-bound lambda-delete-function-url-config-qualifier-length-bounds lambda-delete-function-url-config-version-suffix-in-name-refused-alias-suffix-deleted lambda-function-url-config-lifecycle lambda-function-url-cors-expose-headers-count-and-origin-length-bounds lambda-function-url-cors-max-age-bounds-on-update lambda-function-url-update-cors-expose-header-length-bounds lam-page-list-function-url-configs
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|GetFunctionUrlConfig|2xx->2xx|$.FunctionUrl
Issue-Key: lambda|UpdateFunctionUrlConfig|2xx->2xx|$.FunctionUrl
Issue-Key: lambda|CreateFunctionUrlConfig|2xx->2xx|$.FunctionUrl
Issue-Key: lambda|ListFunctionUrlConfigs|2xx->2xx|$.FunctionUrlConfigs[*].FunctionUrl
Issue-Related: 20261130T011247Z-lambda-mutations-are-normalized-or-silently-dropped-instead.md
Issue-Commit: 756e4f3f64713986baf55b5fe6ecd98dc638cd6a

# Lambda function URL responses announce an unreachable host and keep CORS expose-header case

> _Note: this issue was identified against the code base at commit `756e4f3f64713986baf55b5fe6ecd98dc638cd6a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetFunctionUrlConfig

## Description
Six net-new causes in the Lambda function-URL config surface. All of them are serialization/normalization faults of the same resource: every operation that returns a FunctionUrlConfig emits a FunctionUrl whose host:port is NOT the address the emulator is reached on, and the Cors.ExposeHeaders list is served back with the request's header casing instead of the lower-cased header names AWS stores. There are 6 causes to close; they split into two root causes (causes 1-4 share the URL builder, causes 5-6 share the CORS normalizer).

Cause 1 of 6: GetFunctionUrlConfig returns a FunctionUrl on a host/port that is not the emulator's own listener.
AWS: Smithy: GetFunctionUrlConfig output member FunctionUrl (shape com.amazonaws.lambda#FunctionUrl, @length min 40 max 100), @required. On AWS the value is the address at which the function URL is actually served, so a client can take FunctionUrl straight out of the response and invoke it. The model constrains only its length, so the reachability requirement is recorded behavior only: the fixture's recorded value is a URL served by the endpoint under test.
Emulator: 200, but the FunctionUrl names a per-config random host of the form https://<32-hex>.lambda-url.<region>.localhost:<port>/ whose port is not the data listener the request arrived on (the replay reached the emulator on its own data port and the announced port differed, and differed again between operations in the same run). The replay classifies this as host_not_own.
Why: a client that does what the API is for - create a function URL, then call it - sends its request to an address nothing is listening on. The URL is not merely cosmetically different, it is unusable, and the failure looks like a network error rather than a configuration one. The requirement is not a specific host or port (those are environment-specific and are never asserted) but that the announced authority is the one the emulator serves on.
Fix: the function-URL config serializer / URL builder shared by the four function-URL read-write operations - derive the authority from the listener that is handling the request instead of allocating an unrelated port per config.
Traces: delete-function-url-config-digit-only-qualifier-refused#task#9 (cluster of 15 steps across 11 fixtures).

Cause 2 of 6: UpdateFunctionUrlConfig returns the same non-own host.
AWS: Smithy: UpdateFunctionUrlConfig output member FunctionUrl (@required, @length 40..100); recorded behavior only for reachability, as in cause 1. The URL is stable for the life of the config, so update returns the same URL create returned.
Emulator: 200 with https://<32-hex>.lambda-url.<region>.localhost:<port>/ on a port the emulator does not serve.
Why: as cause 1 - a client that re-reads the URL after changing CORS or auth type still cannot reach it.
Fix: follows from cause 1 (same URL builder, UpdateFunctionUrlConfig's serializer).
Traces: function-url-update-cors-method-six-characters-kept-seven-refused#task#5 (cluster of 6 steps).

Cause 3 of 6: CreateFunctionUrlConfig returns the same non-own host.
AWS: Smithy: CreateFunctionUrlConfig, POST /2021-10-31/functions/{FunctionName}/url, http code 201, output member FunctionUrl (@required, @length 40..100); recorded behavior only for reachability.
Emulator: 201 with a FunctionUrl on a port that is not the emulator's data listener.
Why: this is where a client first learns the URL; everything downstream inherits the unreachable authority.
Fix: follows from cause 1 (CreateFunctionUrlConfig's serializer).
Traces: lam-page-list-function-url-configs#task#5 (cluster of 5 steps).

Cause 4 of 6: ListFunctionUrlConfigs returns the same non-own host in every listed entry.
AWS: Smithy: ListFunctionUrlConfigs output FunctionUrlConfigs[].FunctionUrl (@required, @length 40..100); recorded behavior only for reachability.
Emulator: 200 with $.FunctionUrlConfigs[0].FunctionUrl on a port the emulator does not serve.
Why: a client enumerating a function's URLs gets a list of addresses none of which can be called.
Fix: follows from cause 1 (ListFunctionUrlConfigs' serializer).
Traces: lam-page-list-function-url-configs#task#7 (cluster of 3 steps).

Cause 5 of 6: UpdateFunctionUrlConfig echoes Cors.ExposeHeaders with the request's header casing instead of lower-casing the header names.
AWS: Smithy: Cors.ExposeHeaders targets com.amazonaws.lambda#HeadersList (@length 0..100, member Header @length 0..1024, pattern '.*'), documented as "The HTTP headers in your function response that you want to expose to origins that call your function URL". The model places no case constraint on the member, so the normalization is recorded behavior only: the recording shows AWS storing and returning HTTP header names lower-cased - a request carrying mixed-case names comes back entirely in lower case, element for element and in the same order.
Emulator: 200 with each element preserved exactly as sent (mixed case), so every element of the list differs from AWS's.
Why: HTTP header names are case-insensitive but these strings are compared literally by clients, infrastructure-as-code tools and test assertions. A client that writes a CORS config and then diffs the read-back against its desired state sees every expose-header as changed on the emulator and unchanged on AWS, so it loops re-applying a config that is already correct.
Fix: UpdateFunctionUrlConfig's input normalization for Cors (the Cors value written into state) - lower-case each ExposeHeaders element on write, so every read path serves the normalized form.
Traces: lambda-function-url-cors-expose-headers-count-and-origin-length-bounds#task#7.

Cause 6 of 6: GetFunctionUrlConfig serves the un-normalized ExposeHeaders list back (read side of cause 5).
AWS: as cause 5 - Smithy: Cors.ExposeHeaders / HeadersList; recorded behavior only: the stored, lower-cased names are returned.
Emulator: 200 with the mixed-case names as originally sent.
Why: as cause 5; the read path is where a client detects the drift.
Fix: follows from cause 5 - if normalization is done on write, GetFunctionUrlConfig needs no change; otherwise normalize in the Cors serializer shared by the read paths.
Traces: lambda-function-url-cors-expose-headers-count-and-origin-length-bounds#task#8 (cluster of 2 steps).

No open issue owns any of these six clusters (the replay reports owned_by empty and stub_path empty for all of them).

## Evidence
Cause 1 (delete-function-url-config-digit-only-qualifier-refused#task#9, GetFunctionUrlConfig): status 200==200; $.FunctionUrl host_not_own - expected '<shaped-not-asserted>' (the recorded URL is served by the recorded endpoint), got 'https://1c94e26277c145fa9f1dfa7b98cf4648.lambda-url.us-west-2.localhost:39207/' while the emulator was reached on its own data listener (health reported the data listener on a different port). affected_count 15, including function-url-update-cors-method-six-characters-kept-seven-refused#task#6/#task#8, lambda-create-function-url-config-auth-type-enum#task#8, lambda-delete-function-url-config-partial-arn-name-length-bound#task#8, lambda-delete-function-url-config-qualifier-length-bounds#task#8, lambda-delete-function-url-config-version-suffix-in-name-refused-alias-suffix-deleted#task#8, lambda-function-url-config-lifecycle#task#9, lambda-function-url-cors-expose-headers-count-and-origin-length-bounds#task#6/#task#13, lambda-function-url-cors-max-age-bounds-on-update#task#7/#task#9/#task#11, lambda-function-url-update-cors-expose-header-length-bounds#task#6/#task#8.

Cause 2 (function-url-update-cors-method-six-characters-kept-seven-refused#task#5, UpdateFunctionUrlConfig): status 200==200; $.FunctionUrl host_not_own, got 'https://d82c717462304504921513c5185fd59a.lambda-url.us-west-2.localhost:43915/'. affected_count 6.

Cause 3 (lam-page-list-function-url-configs#task#5, CreateFunctionUrlConfig): status 201==201; $.FunctionUrl host_not_own, got 'https://bba7784f673145b9b15a3404f44784c0.lambda-url.us-west-2.localhost:33019/'. affected_count 5.

Cause 4 (lam-page-list-function-url-configs#task#7, ListFunctionUrlConfigs): status 200==200; $.FunctionUrlConfigs[0].FunctionUrl host_not_own, got 'https://bba7784f673145b9b15a3404f44784c0.lambda-url.us-west-2.localhost:33019/'. affected_count 3. (The three distinct announced ports above are all different from each other and from the port the replay connected to; the defect is the authority not being the emulator's own, not any particular value.)

Cause 5 (lambda-function-url-cors-expose-headers-count-and-origin-length-bounds#task#7, UpdateFunctionUrlConfig): status 200==200; $.Cors.ExposeHeaders[0] expected 'x-expose-000', got 'X-Expose-000'; [1] expected 'x-expose-001', got 'X-Expose-001'; ... the same lower-case-vs-sent-case mismatch on all 100 elements (indices 0..99 all reported).

Cause 6 (lambda-function-url-cors-expose-headers-count-and-origin-length-bounds#task#8, GetFunctionUrlConfig): same 100-element mismatch on $.Cors.ExposeHeaders[0..99]; affected_count 2 (also #task#11).

## Steps to Reproduce
1. git_clone, then replay_wire_corpus.
2. Causes 1-4: replay any function-URL fixture, e.g. lam-page-list-function-url-configs. Step task#5 creates a function URL config (201) and step task#7 lists them; compare the host:port in $.FunctionUrl / $.FunctionUrlConfigs[0].FunctionUrl against the data listener the request was sent to - they differ, and the announced port differs between operations in one run. delete-function-url-config-digit-only-qualifier-refused#task#9 shows it on the Get path and function-url-update-cors-method-six-characters-kept-seven-refused#task#5 on the Update path.
3. Causes 5-6: replay fixture lambda-function-url-cors-expose-headers-count-and-origin-length-bounds. Step task#7 sends UpdateFunctionUrlConfig with a Cors.ExposeHeaders list of 100 mixed-case header names ('X-Expose-000'...); the response echoes them with the sent casing instead of lower-cased. Step task#8 reads the config back with GetFunctionUrlConfig and the mixed-case values persist.
