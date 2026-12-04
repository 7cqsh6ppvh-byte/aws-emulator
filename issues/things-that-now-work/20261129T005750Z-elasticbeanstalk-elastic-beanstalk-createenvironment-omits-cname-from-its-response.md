Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elasticbeanstalk.eb-create-environment-with-a-cname-prefix-already-in-use-rejected
Issue-Shape-Id: com.amazonaws.elasticbeanstalk#AWSElasticBeanstalkService
Issue-Key: elasticbeanstalk.eb-create-environment-with-a-cname-prefix-already-in-use-rejected|_assert_cname_takes#44|AssertionError|assert isinstance(cname, str) and cname, f"{what}: expected a CNAME, got {cname!r}"
Issue-Commit: a683f8311719090b58baa5d52d8795a15e8ca76e

# Elastic Beanstalk CreateEnvironment omits CNAME from its response: a Launching environment that reserved a CNAME prefix reports no CNAME (1 cause)

> _Note: this issue was identified against the code base at commit `a683f8311719090b58baa5d52d8795a15e8ca76e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEnvironment

## Description
This issue carries 1 cause.

Cause 1 of 1: CreateEnvironment answers 200 with an EnvironmentDescription whose CNAME member is absent, even when the request supplied a CNAMEPrefix that the same call accepted (and therefore reserved). Failing check: elasticbeanstalk.eb-create-environment-with-a-cname-prefix-already-in-use-rejected.

AWS: Smithy (services/service-com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice/smithy-model/com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice.json): CreateEnvironment output shape is EnvironmentDescription; member CNAME targets DNSCname with @length min 1 max 255, documented 'The URL to the CNAME for this environment'. Input member CNAMEPrefix targets DNSCnamePrefix (@length 4..63), documented 'If specified, the environment attempts to use this value as the prefix for the CNAME in your Elastic Beanstalk environment URL. If not specified, the CNAME is generated automatically by appending a random alphanumeric string to the environment name.' Recorded behavior: AWS resolves the environment's CNAME at launch time and returns it in the CreateEnvironment response itself — the recording has the response carrying Status 'Launching' AND a populated CNAME whose leading label is the requested prefix, with the region and the 'elasticbeanstalk' label in the remaining labels (a DNS name of the shape <prefix>.<generated-label>.<region>.elasticbeanstalk.com; the generated label, ids and the concrete prefix value are per-run and are not the requirement — the requirement is that the member is present and is the environment's CNAME built from the requested prefix). The CNAME is not deferred to a later Ready read: the create response already publishes it, which is why the prefix is immediately unavailable to a second create.

Emulator: CreateEnvironment returns 200 with EnvironmentName, EnvironmentId, Status 'Launching' etc., but NO CNAME member at all — the deserialized response has CNAME = None. The handler builds its output from a just-launched environment record and documents the omission as intentional: services/service-com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice/src/ops/create_environment.rs lines 20-21 state 'The environment is ASSIGNED the CNAME its launch reserved once that provisioning finishes, so this response reports no CNAME yet', and line 687 builds the output with crate::state::environment_description!(CreateEnvironmentOutput, &environment) from the Launching record. The prefix IS reserved by that same call (the handler rejects a prefix held by a live environment at lines 531-549 with InvalidParameterValue 'DNS name (<cname>) is not available.'), so the emulator reserves the name while refusing to report it. Note the CNAME the emulator later publishes on DescribeEnvironments is itself a host:port/path value rather than a DNS name, which open issues 20261128T223121Z-elasticbeanstalk-elastic-beanstalk-describeenvironments-returns-cname-and-endpointurl-as.md, 20261126T073353Z-elasticbeanstalk-elastic-beanstalk-describeenvironments-publishes-a-cname-on-an.md and 20261124T063442Z-elasticbeanstalk-elastic-beanstalk-environment-cname-is-published-as-host.md already describe; none of them covers CreateEnvironment omitting the member outright, and this check fails on the member being absent (None), not on its form — the harness grades a host the target publishes as its own by form, so a present emulator-shaped CNAME would have passed this assertion.

Why: CreateEnvironment's response is the only place a client learns the URL of the environment it just launched without polling. Deployment tooling that reads CNAME from the create response to print the application URL, to create a Route 53 alias/CNAME record, to seed a health probe, or to hand the endpoint to a downstream step, gets a null and either crashes on the missing key or publishes an empty host. A client also cannot tell from the response that the prefix it asked for was actually granted, even though the emulator has already reserved it against further creates.

Fix: the CreateEnvironment handler's response construction and the environment state that backs it — the environment's CNAME must be resolved when the launch reserves the prefix (or generates one from the environment name) and must be emitted in the CreateEnvironment EnvironmentDescription, not only after the environment settles.

Traces: behavioral check elasticbeanstalk.eb-create-environment-with-a-cname-prefix-already-in-use-rejected (assertion at its line 422: `_assert_cname_takes(ctx, ok.get("CNAME"), fresh, ...)` -> 'the accepted create must take the fresh prefix: expected a CNAME, got None').

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 173/184 passed; this check reported [mismatch] under '### elasticbeanstalk'.

Failing check: elasticbeanstalk.eb-create-environment-with-a-cname-prefix-already-in-use-rejected
  File "check_elasticbeanstalk_eb_create_environment_with_a_cname_prefix_already_in_use_rejected.py", line 422, in run
    _assert_cname_takes(ctx, ok.get("CNAME"), fresh, "the accepted create must take the fresh prefix")
  File "...", line 442, in _assert_cname_takes
    assert isinstance(cname, str) and cname, f"{what}: expected a CNAME, got {cname!r}"
  AssertionError: the accepted create must take the fresh prefix: expected a CNAME, got None

Everything the check asserts before this point passed against the emulator, which isolates the divergence to the create response alone:
  - the first environment reached Ready and served its nonce over its published CNAME;
  - re-using that live environment's CNAMEPrefix was refused with InvalidParameterValue and the message 'DNS name (<cname>) is not available.' (fixed text 'DNS name (' ... ') is not available.'; the variable part is the CNAME currently held, taken from the emulator's environment state);
  - CheckDNSAvailability reported Available=false for the held prefix;
  - the refused create left no environment behind and did not disturb the live one;
  - the identical create with a FRESH prefix was accepted and returned EnvironmentName == the requested name and Status == 'Launching'.
  - that same accepted response then carried CNAME = None.

So the emulator accepts the create, reserves the fresh prefix, reports Status 'Launching', and omits CNAME; AWS returns the environment's CNAME in that same response (leading label = the requested prefix, with the region and an 'elasticbeanstalk' label following). Per-run values (the generated prefix, environment ids, the host the emulator publishes) are not the requirement.

Code evidence: services/service-com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice/src/ops/create_environment.rs lines 20-21 (documented decision to report no CNAME), lines 531-549 (the prefix IS validated and treated as reserved in the same call), line 687 (output built from the Launching environment record).
Model evidence: CreateEnvironment output_shape EnvironmentDescription, member CNAME -> DNSCname @length {min 1, max 255}, 'The URL to the CNAME for this environment'.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from this checkout.
2. Replay the behavioral suite (simparity-behavioral-aws-v1), check elasticbeanstalk.eb-create-environment-with-a-cname-prefix-already-in-use-rejected.
3. Or by hand against the emulator's elasticbeanstalk endpoint: CreateApplication; CreateStorageLocation; PutObject a source bundle; CreateApplicationVersion with Process=true and wait for PROCESSED.
4. CreateEnvironment with an unused CNAMEPrefix, a SolutionStackName and valid OptionSettings. The call returns 200 with Status 'Launching'.
5. Read CNAME from that CreateEnvironment response: the member is absent (None) instead of the environment's CNAME built from the prefix supplied in step 4.
6. Confirm the name was nonetheless reserved: CheckDNSAvailability with the same prefix reports Available=false, and a second CreateEnvironment with that prefix is refused with InvalidParameterValue 'DNS name (<cname>) is not available.'
