Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elasticbeanstalk.environment-create-enters-launching
Issue-Shape-Id: com.amazonaws.elasticbeanstalk#AWSElasticBeanstalkService
Issue-Key: elasticbeanstalk.environment-create-enters-launching|run#12|AssertionError|assert "CNAME" not in resp, (
Issue-Commit: ffea05324d959c36bd115901fbfa7e8ac541a010

# Elastic Beanstalk CreateEnvironment reports a CNAME on an environment that is still Launching (1 cause)

> _Note: this issue was identified against the code base at commit `ffea05324d959c36bd115901fbfa7e8ac541a010`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateEnvironment

## Description
This issue carries 1 cause.

Cause 1 of 1: CreateEnvironment's immediate response already carries a CNAME member, although the environment it just accepted is still in Launching and has no provisioned endpoint. Failing check: elasticbeanstalk.environment-create-enters-launching.

AWS: Smithy (services/service-com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice/smithy-model/com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice.json): CreateEnvironment output shape is EnvironmentDescription; its CNAME member targets DNSCname with @length {min 1, max 255}, is NOT required, and is documented as 'The URL to the CNAME for this environment'. EndpointURL is likewise optional. The model therefore permits the member to be absent, and recorded behavior only: AWS accepts CreateEnvironment synchronously and returns the environment with Status 'Launching' and Health 'Grey', with identity members populated (EnvironmentName, EnvironmentId 'e-*', EnvironmentArn, ApplicationName, SolutionStackName, Tier) and the provisioning-derived members — CNAME among them — OMITTED, because no DNS name has been assigned to the environment yet. Status 200 on both sides; this is a response-shape divergence, not a refusal.

Emulator: the CreateEnvironment 200 response contains a CNAME member at creation time, before anything is provisioned, so a key AWS does not send at this point in the lifecycle is present. The check asserts 'CNAME' not in resp and fails with AssertionError: 'CreateEnvironment must not report a CNAME before the environment is provisioned'. (The concrete value is per-run and is not the requirement; the requirement is that the member is absent until the environment leaves Launching and an endpoint exists.)

Why: a client uses the presence of CNAME as the signal that an environment has a reachable endpoint — deployment tooling reads it straight off the create response, writes it into a Route 53 record, a certificate SAN or a health probe, and skips the wait for Ready. Against AWS that code path cannot fire because the member is absent; against the emulator it fires immediately with a name that points at nothing, so the deploy is reported as finished while the environment is still launching.

Fix: the CreateEnvironment handler's EnvironmentDescription projection in the elasticbeanstalk service crate, and the environment state it reads: CNAME (and any other endpoint-derived member) must only be emitted once the environment has been provisioned out of Launching, and left unset in the create response.

Related but not covering: the open issues 20261124T063442Z-elasticbeanstalk-elastic-beanstalk-environment-cname-is-published-as-host.md, 20261128T223121Z-elasticbeanstalk-elastic-beanstalk-describeenvironments-returns-cname-and-endpointurl-as.md and 20261202T081434Z-elasticbeanstalk-elastic-beanstalk-environment-endpoint-identity-is-published-as.md all concern the FORMAT of a published CNAME/EndpointURL (host:port/path instead of a DNS name) on a Ready environment; none of them concerns the member being present at all on a Launching environment, and none carries this check.

Traces: behavioral check elasticbeanstalk.environment-create-enters-launching (assertion at check_elasticbeanstalk_environment_create_enters_launching.py line 230).

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 173/184 passed; elasticbeanstalk 166/175.

[mismatch] elasticbeanstalk.environment-create-enters-launching
  File "check_elasticbeanstalk_environment_create_enters_launching.py", line 230, in run
    assert "CNAME" not in resp, (
  AssertionError: CreateEnvironment must not report a CNAME before the environment is provisioned

The same response passes every preceding assertion on the create result — Status == 'Launching', Health == 'Grey', EnvironmentId starts with 'e-', EnvironmentArn ends with '<application>/<environment>', ApplicationName echoed, SolutionStackName echoed, Tier.Name == 'WebServer' — so the divergence is isolated to the presence of the CNAME member.

Expected (AWS): the CreateEnvironment 200 response has no CNAME member while the environment is Launching.
Actual (emulator): the CreateEnvironment 200 response includes CNAME.

Model evidence: EnvironmentDescription.CNAME -> DNSCname, @length {min 1, max 255}, optional, 'The URL to the CNAME for this environment'.

## Steps to Reproduce
1. Clone the repo and boot the emulator built from this checkout.
2. elasticbeanstalk CreateApplication with a fresh application name.
3. elasticbeanstalk CreateEnvironment under that application with a fresh environment name, a SolutionStackName taken from ListAvailableSolutionStacks, and no CNAMEPrefix.
4. Inspect the 200 CreateEnvironment response: Status is 'Launching' and Health is 'Grey', yet a CNAME member is present. AWS omits CNAME at this point in the lifecycle.
5. Replay behavioral check elasticbeanstalk.environment-create-enters-launching to confirm; it fails at the `assert "CNAME" not in resp` assertion.
