Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.env-vars-exactly-4kb-accepted-one-byte-over-rejected-at-create lambda.image-config-working-directory-length-limit-rejected lambda.blueprint-tag-list-tags-rejected-for-a-bare-function-name
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.env-vars-exactly-4kb-accepted-one-byte-over-rejected-at-create|_error#8|AssertionError|raise AssertionError(f"expected the call to be refused, but it succeeded: {str(result)[:400]}")
Issue-Key: lambda.image-config-working-directory-length-limit-rejected|expect_error#9|AssertionError|assert got_message == message, f"unexpected message {got_message!r}"
Issue-Key: lambda.blueprint-tag-list-tags-rejected-for-a-bare-function-name|run#9|AssertionError|assert msg == expected, f"ListTags: expected the exact ValidationException message {expected!r}, got {msg!r}"
Issue-Commit: a7f1289ebad7ce74bd6f83e124de57863a55586f

# lambda: 3 net-new causes — the 4 KB environment budget accepts one byte over at CreateFunction, an image function's role check runs after the image lookup, and the ListTags pattern refusal omits the layer ARN alternative

> _Note: this issue was identified against the code base at commit `a7f1289ebad7ce74bd6f83e124de57863a55586f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFunction, ListTags

## Resolution (read this before reading the report below)
Cause 1 and cause 3 are closed: the environment budget is measured on, and reported from, the
compact JSON rendering of the variables (`src/state/environment_rules.rs`), and the tagging
surface's `Resource` pattern carries the layer alternative (`smithy-model/local-additions.json`).
Both of their replay checks pass.

Cause 2 is closed for the ordering it names: `CreateFunction` now screens the execution role
BEFORE it follows the deployment package's references (image, Amazon S3 object, signature,
source key), pinned by `tests/all/create_function_precondition_order.rs`.

Its recorded check `lambda.image-config-working-directory-length-limit-rejected` still fails,
and NOT on the ordering: that request names a role this account's IAM holds no record of, and
this tree deliberately SERVES such a role for a function's execution role
(`services/common/src/iam_role.rs`, `held_role_is_unassumable`). That absent-role policy is the
subject of its own open report,
`issues/things-that-do-not-work/20261109T163411Z-cloudformation-iam-lambda-s3-lambda-createfunction-accepts-a-role-arn-that-names.md`,
and `issues/things-that-now-work/human-lambda-createcapacityprovider-refuses-an-operator-role-absen.md`
asks that the execution-role reading not be changed from inside another fix. Closing that report
is what makes this check pass.

## Description
Three independent net-new causes in the lambda control plane, clustered from three failing behavioral checks. Each must be closed before this issue is submitted.

Cause 1 of 3: CreateFunction accepts an Environment whose variables are one byte past the 4 KB budget.
AWS: the environment budget is 4 KB and inclusive, measured on the compact JSON serialization of Environment.Variables — a variable set measuring exactly 4096 bytes is created and every byte reaches the guest, and a set measuring 4097 bytes is refused InvalidParameterValueException (400) with the message "Lambda was unable to configure your environment variables because the environment variables you have provided exceeded the 4KB limit. Measured size: <measured size> bytes" (fixed text; its one variable part is the measured size computed from the request), and the refused create leaves nothing behind — a following GetFunction answers ResourceNotFoundException. Smithy: Environment.Variables -> EnvironmentVariables carries NO length constraint, so this is a service-side budget, not a modeled one (recorded behavior plus https://docs.aws.amazon.com/lambda/latest/dg/configuration-envvars.html).
Emulator: CreateFunction with a two-variable Environment whose compact JSON serialization is exactly one byte over the limit is ACCEPTED — HTTP 201, a full function configuration in the body — so the boundary sits above AWS's and the refusal never happens. The emulator's budget is evidently measured on a smaller quantity than the compact JSON of the map (the sum of the names and values, which for a two-variable set is ~15 bytes short of the JSON rendering), so a request AWS refuses lands inside the emulator's budget.
Why: a client that relies on the 4 KB refusal to catch an oversized configuration before deploy gets a function the real service would never have created, and the same deployment then fails only against AWS.
Fix: the CreateFunction/UpdateFunctionConfiguration environment-budget validation and the single measure the budget check and the refusal message share (the emulator's measured-environment-bytes helper in the lambda crate's state module). Open issue 20261128T180500Z-lambda-environment-budget-refusal-reports-the-wrong-measured-size.md covers only WHICH number the refusal reports for a different check; it does not cover this boundary, where no refusal is produced at all. Whatever convention lands, the boundary must be inclusive at 4096 bytes of compact-JSON variables and must refuse at 4097.
Traces: lambda.env-vars-exactly-4kb-accepted-one-byte-over-rejected-at-create.

Cause 2 of 3: CreateFunction for an Image package resolves the image before checking that the role can be assumed, so the wrong precondition is reported.
AWS: for PackageType=Image, CreateFunction screens the request in a fixed order — modeled parameter constraints first (Smithy: ImageConfig.WorkingDirectory @length max 1000; over the limit AWS answers 400 ValidationException "1 validation error detected: Value '<the value sent>' at 'imageConfig.workingDirectory' failed to satisfy constraint: Member must have length less than or equal to 1000", whose only variable part is the value from the request), then the execution role. A request that is valid at the 1000-character limit but names a role that does not exist is refused InvalidParameterValueException with the fixed sentence "The role defined for the function cannot be assumed by Lambda." even though the ImageUri also names an image that does not exist — role assumability is decided before the image is looked up.
Emulator: the over-limit leg is refused correctly, but the at-limit leg is refused with the right code and the wrong message: "Source image <image-uri> does not exist. Provide a valid source image." (the image URI being the value from the request). The image lookup runs before the role check, so the role refusal is unreachable whenever the image is also absent.
Why: a client creating an image-packaged function with a freshly created role is told to fix its image instead of waiting for role propagation, and retries the wrong thing; refusal ordering is observable contract.
Fix: the precondition ordering in CreateFunction's handler/validation for PackageType=Image — modeled parameter validation, then role assumability, then image resolution.
Traces: lambda.image-config-working-directory-length-limit-rejected.

Cause 3 of 3: the ListTags ValidationException quotes a resource pattern that omits the layer ARN alternative.
AWS: Smithy: ListTags binds Resource as an @httpLabel on GET /2017-03-31/tags/{Resource}, target TaggableResource, @required, @length 1-10000, @pattern "^arn:(aws[a-zA-Z-]*):lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\\d{1}:\\d{12}:(function:...|code-signing-config:...|event-source-mapping:...|(capacity-provider|network-connector):...)$". A bare function name (not an ARN) fails the pattern and AWS refuses 400 ValidationException with the front-door sentence "1 validation error detected: Value '<the value sent>' at 'resource' failed to satisfy constraint: Member must satisfy regular expression pattern: <pattern>". Fixed text is everything but the value, which comes from the request; the member path 'resource' and the pattern itself are fixed text AWS prints. The pattern AWS prints carries a layer alternative, "|layer:([a-zA-Z0-9-_]+)|", between the function: and code-signing-config: alternatives — recorded behavior, and the on-disk Smithy model's pattern does NOT carry it, so the recording is the authority here.
Emulator: the status, the code and every other word of the message match, but the quoted pattern omits "|layer:([a-zA-Z0-9-_]+)" — its alternation runs straight from the function: alternative to code-signing-config:.
Why: the quoted pattern is the only machine-readable statement of which ARN forms ListTags accepts; a client or SDK that reads it is told a layer ARN is not a taggable Lambda resource, and a byte-comparison against AWS's refusal fails.
Fix: the pattern literal the lambda tagging surface's Resource validation uses to build its ValidationException message (and to accept resource ARNs) — it must carry the layer alternative AWS prints, not the on-disk model's shorter pattern.
Traces: lambda.blueprint-tag-list-tags-rejected-for-a-bare-function-name.

## Evidence
Cause 1 — lambda.env-vars-exactly-4kb-accepted-one-byte-over-rejected-at-create:
Expected: CreateFunction refused InvalidParameterValueException, message "Lambda was unable to configure your environment variables because the environment variables you have provided exceeded the 4KB limit. Measured size: 4097 bytes" (4097 = the size measured from that request), nothing created; the 4096-byte twin accepted and readable back verbatim.
Actual: AssertionError: expected the call to be refused, but it succeeded: {'ResponseMetadata': {... 'HTTPStatusCode': 201 ...}, 'FunctionName': 'sim2real-behav-l8-env4097-...', 'FunctionArn': 'arn:aws:lambda:us-west-2:0000...'}.

Cause 2 — lambda.image-config-working-directory-length-limit-rejected:
CreateFunction(PackageType=Image, Code.ImageUri=<nonexistent image>, Role=<nonexistent role>, ImageConfig.WorkingDirectory='/'+999*'a').
Expected: InvalidParameterValueException, message "The role defined for the function cannot be assumed by Lambda."
Actual: InvalidParameterValueException, message 'Source image <account>.dkr.ecr.<region>.amazonaws.com/sim2real-nonexistent@sha256:<digest> does not exist. Provide a valid source image.' (AssertionError: unexpected message).
The same call with WorkingDirectory one character longer is refused correctly with the ValidationException length sentence, so only the ordering of the role/image preconditions diverges.

Cause 3 — lambda.blueprint-tag-list-tags-rejected-for-a-bare-function-name:
ListTags with a bare function name as Resource.
Expected message: "1 validation error detected: Value '<name>' at 'resource' failed to satisfy constraint: Member must satisfy regular expression pattern: arn:(aws[a-zA-Z-]*):lambda:(eusc-)?[a-z]{2}((-gov)|(-iso([a-z]?)))?-[a-z]+-\\d{1}:\\d{12}:(function:[a-zA-Z0-9-_]+(:(\\$LATEST|[a-zA-Z0-9-_]+))?|layer:([a-zA-Z0-9-_]+)|code-signing-config:csc-[a-z0-9]{17}|event-source-mapping:...|(capacity-provider|network-connector):[a-zA-Z0-9-_]{1,64})".
Actual message: identical except the alternation lacks "|layer:([a-zA-Z0-9-_]+)" — it reads "...(function:[a-zA-Z0-9-_]+(:(\\$LATEST|[a-zA-Z0-9-_]+))?|code-signing-config:csc-[a-z0-9]{17}|...".

## Steps to Reproduce
Cause 1:
1. Build two environment variables whose compact JSON serialization (json.dumps(vars, separators=(',',':'))) is exactly 4097 bytes.
2. lambda CreateFunction(Runtime=python3.12, Code.ZipFile=<small zip>, Environment={'Variables': those}).
3. AWS refuses 400 InvalidParameterValueException quoting the measured size and creates nothing; the emulator answers 201 and creates the function.
4. Repeat at exactly 4096 bytes: both accept, and GetFunctionConfiguration must return the variables verbatim.

Cause 2:
1. lambda CreateFunction(FunctionName=<new>, PackageType='Image', Code={'ImageUri': '<account>.dkr.ecr.<region>.amazonaws.com/does-not-exist@sha256:<64 zeros>'}, Role='arn:aws:iam::<account>:role/does-not-exist', ImageConfig={'WorkingDirectory': '/' + 'a'*999}).
2. AWS refuses InvalidParameterValueException "The role defined for the function cannot be assumed by Lambda."; the emulator refuses with the source-image sentence instead.
3. Repeat with 'a'*1000 to confirm the ValidationException length refusal still precedes both.

Cause 3:
1. lambda ListTags(Resource='<a bare function name, not an ARN>').
2. Compare the ValidationException message byte for byte: the quoted regular expression must contain the layer:([a-zA-Z0-9-_]+) alternative.
