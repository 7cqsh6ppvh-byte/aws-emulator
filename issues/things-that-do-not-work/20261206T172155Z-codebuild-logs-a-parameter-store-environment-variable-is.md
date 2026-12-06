Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: codebuild__logs.codebuild-parameter-store-env-var-resolves-and-its-exact-value-is-masked-in-the-log
Issue-Key: codebuild__logs.codebuild-parameter-store-env-var-resolves-and-its-exact-value-is-masked-in-the-log|run#28|AssertionError|assert exported.get("SIM2REAL_DIGEST") == expected_digest, (
Issue-Commit: b99741aca46d012455e5bb97a30211cc2a10a209

# codebuild__logs: a PARAMETER_STORE environment variable is never resolved from SSM Parameter Store — the build container receives an empty value instead of the parameter's value

> _Note: this issue was identified against the code base at commit `b99741aca46d012455e5bb97a30211cc2a10a209`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartBuild

## Description
Cause 1 of 1: an environment variable declared with type PARAMETER_STORE is not substituted with the SSM parameter's value when the build runs; the container sees an empty string. Failing check: codebuild__logs.codebuild-parameter-store-env-var-resolves-and-its-exact-value-is-masked-in-the-log.

AWS: Smithy: codebuild#EnvironmentVariable$type targets EnvironmentVariableType with values PLAINTEXT, PARAMETER_STORE, SECRETS_MANAGER, and documents PARAMETER_STORE as "An environment variable stored in Systems Manager Parameter Store. For environment variables of this type, specify the name of the parameter as the value of the EnvironmentVariable. The parameter value will be substituted for the name at runtime." So at build time the variable holds the parameter's VALUE (as read by ssm:GetParameter under the project's service role); the project record keeps the parameter NAME in EnvironmentVariable$value, and the resolved value must not appear in the build log or in the BatchGetBuilds/BatchGetProjects responses. The requirement is the substitution rule, not any one parameter's value.

Emulator: the build succeeds but the variable is empty inside the container. The buildspec exports sha256 of the variable's content and the emulator reports e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855 — the sha256 of the empty string — where the digest of the stored parameter value was expected. The check distinguishes a third possibility, passing the parameter NAME through unresolved, and reports its digest separately; the emulator matched neither, so it substituted nothing at all.

Why: every build that reads configuration or credentials from Parameter Store via a typed environment variable runs with that variable unset. Commands branch on an empty value or fail silently; a client cannot tell a resolution failure from a legitimately empty parameter, and the masking contract that depends on a resolved value being present is untestable.

Fix: the CodeBuild StartBuild path that materialises the build environment — the resolution of EnvironmentVariable entries whose type is PARAMETER_STORE (and, by the same rule, SECRETS_MANAGER) must read the named parameter under the project's serviceRole and inject its value, while the project/build records continue to report the parameter name.

Traces: the check id above.

## Evidence
Expected: with SSM parameter <name> holding value V and the project declaring environmentVariables=[{name:'SIM2REAL_PARAM', value:<name>, type:'PARAMETER_STORE'}], the container's ${SIM2REAL_PARAM} is V — so the exported SIM2REAL_DIGEST equals sha256(V) and ${#SIM2REAL_PARAM} equals len(V).
Actual: 'AssertionError: the container must have held the RESOLVED parameter value, whose sha256 is \'e4ac97888bc5fb75a48bc4d7886eaedd655d3c1fd2dfe4a0c3701aff87e3e49d\'; it exported \'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\'. A target that passed the parameter NAME through unresolved would report \'2661ea6104d144a3e960fd47e872404b8fb3269edc4fc9536448d16468ef4eda\'. All exported: {\'SIM2REAL_DIGEST\': \'e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\'}' — e3b0c442… is sha256 of the empty string, i.e. the variable was empty in the container.

## Steps to Reproduce
1. ssm:PutParameter(Name='/sim2real/<unique>', Value=<28-char token>, Type='String').
2. Create a CodeBuild service role allowed ssm:GetParameter/GetParameters on that parameter ARN plus logs:CreateLogStream/PutLogEvents.
3. CreateProject on source type NO_SOURCE with an inline buildspec that exports SIM2REAL_DIGEST="$(printf '%s' "${SIM2REAL_PARAM}" | sha256sum | cut -d' ' -f1)", and environment.environmentVariables=[{name:'SIM2REAL_PARAM', value:'/sim2real/<unique>', type:'PARAMETER_STORE'}].
4. StartBuild, poll BatchGetBuilds to buildComplete.
5. exportedEnvironmentVariables.SIM2REAL_DIGEST is sha256('') instead of sha256 of the parameter's value.
