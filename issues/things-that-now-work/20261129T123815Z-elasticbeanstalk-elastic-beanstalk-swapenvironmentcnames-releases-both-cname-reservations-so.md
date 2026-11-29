Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elasticbeanstalk.e2e-swap-cnames-then-dns-check-flips
Issue-Shape-Id: com.amazonaws.elasticbeanstalk#AWSElasticBeanstalkService
Issue-Key: elasticbeanstalk.e2e-swap-cnames-then-dns-check-flips|run#30|AssertionError|assert dns1["Available"] is False, (
Issue-Commit: 7d82dbfde246c310b5fe4e0c6ed99f2c9bec19bf

# Elastic Beanstalk SwapEnvironmentCNAMEs releases both CNAME reservations, so CheckDNSAvailability reports an in-use prefix as available (1 cause)

> _Note: this issue was identified against the code base at commit `7d82dbfde246c310b5fe4e0c6ed99f2c9bec19bf`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SwapEnvironmentCNAMEs

## Description
This issue carries 1 cause.

Cause 1 of 1: after SwapEnvironmentCNAMEs exchanges the CNAMEs of two Ready environments, CheckDNSAvailability reports BOTH swapped prefixes as available (Available=true) and returns a FullyQualifiedCNAME for them, even though each prefix is still the live address of one of the two environments (the one it was swapped onto). Failing check: elasticbeanstalk.e2e-swap-cnames-then-dns-check-flips.

AWS: Smithy (services/service-com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice/smithy-model/com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice.json): CheckDNSAvailability input CNAMEPrefix -> DNSCnamePrefix @length 4..63 required; output members Available -> CnameAvailability, documented 'Indicates if the specified CNAME is available: true : The CNAME is available. false : The CNAME is not available.', and FullyQualifiedCNAME -> DNSCname @length 1..255, documented 'The fully qualified CNAME to reserve when CreateEnvironment is called with the provided prefix.' SwapEnvironmentCNAMEs is documented as 'Swaps the CNAMEs of two environments' and models no errors; its output is Unit. Recorded behavior: a swap MOVES each environment's CNAME (and with it the hold on that name) to the other environment — neither name becomes free, because each is still the DNS name an existing environment answers at. So after the swap, CheckDNSAvailability on either of the two prefixes answers 200 with Available=false and OMITS FullyQualifiedCNAME entirely (the member is absent, not empty — measured on real AWS and asserted by the check), exactly as it does for a prefix held by a never-swapped environment. The prefix values, environment names and generated labels are per-run and are not the requirement; the requirement is that a prefix an existing environment currently answers at is reported unavailable, with no FullyQualifiedCNAME, whether the environment got that name at create time or from a swap.

Emulator: the swap handler deliberately drops both reservations instead of exchanging them, and CheckDNSAvailability keys availability solely on that reservation. SwapEnvironmentCNAMEs writes environment.cname = <the other side's cname> and then environment.reserved_cname = None for BOTH environments (services/.../src/ops/swap_environment_cnam_es.rs lines 230-248, with the comment 'the exchange transfers no reservation ... the name it gave away is reserved by nobody'). CheckDNSAvailability then computes available = is_legal_cname_prefix(prefix) && environment_reserving_cname_prefix(&store, &region, prefix).is_none() (services/.../src/ops/check_dns_availability.rs lines 156-162, with the comment at lines 148-155 stating that 'a prefix whose reservation has been released answers available even while the name it forms still reaches the environment a swap handed it to'), and emits fully_qualified_cname only when available is true (lines 173-174). Replay observed: after a successful swap in which DescribeEnvironments correctly reports each environment under the other's former CNAME, check_dns_availability(CNAMEPrefix=<env1's original prefix>) answered 200 with {'Available': True, 'FullyQualifiedCNAME': '<prefix>.<region>.elasticbeanstalk.com'} where AWS answers {'Available': False} with no FullyQualifiedCNAME member. The same divergence applies symmetrically to the second prefix.

Why: a client uses CheckDNSAvailability to decide whether a name is free before claiming it. After a blue/green CNAME swap — the whole point of this operation — the emulator advertises both live URLs as available and even hands back the fully qualified CNAME to 'reserve', so tooling concludes the production URL of the just-promoted environment is unclaimed. It will then try to create a new environment on a prefix that is actually serving traffic (and the emulator, holding no reservation for it either, will not refuse that create as AWS does with InvalidParameterValue 'DNS name (<cname>) is not available.'), silently colliding with or hijacking the live address. Blue/green promotion and rollback scripts that assert the swapped prefix is in use after a swap fail outright.

Fix: the SwapEnvironmentCNAMEs handler's state write must transfer each environment's CNAME reservation along with the CNAME (so the two reservations are exchanged, not cleared), or the availability predicate behind CheckDNSAvailability must treat the CNAME a live environment currently answers at as a claim on that prefix rather than consulting the reservation alone; CheckDNSAvailability must then answer Available=false and omit FullyQualifiedCNAME for such a prefix. This belongs in the swap handler's state mutation plus the shared environment/CNAME reservation lookup in the service state; file/line citations are under Traces.

Traces: behavioral check elasticbeanstalk.e2e-swap-cnames-then-dns-check-flips, assertion at its line 91 (`assert dns1["Available"] is False`), with the follow-on assertion at line 94 ('real AWS omits FullyQualifiedCNAME once a prefix is taken'). Code: services/service-com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice/src/ops/swap_environment_cnam_es.rs lines 230-248 (reserved_cname = None on both sides); services/service-com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice/src/ops/check_dns_availability.rs lines 148-174 (availability derived from the reservation only; FullyQualifiedCNAME emitted when available). Related but NOT covering this cause: open issue 20261129T005750Z-elasticbeanstalk-elastic-beanstalk-createenvironment-omits-cname-from-its-response.md (CreateEnvironment omitting the CNAME member) and the CNAME-form issues 20261128T223121Z-elasticbeanstalk-elastic-beanstalk-describeenvironments-returns-cname-and-endpointurl-as.md / 20261126T073353Z-elasticbeanstalk-elastic-beanstalk-describeenvironments-publishes-a-cname-on-an.md / 20261124T063442Z-elasticbeanstalk-elastic-beanstalk-environment-cname-is-published-as-host.md — this check passed every CNAME-form step (both environments reached Ready and the swap was observed on DescribeEnvironments) and fails only on the post-swap availability report.

## Evidence
Behavioral suite simparity-behavioral-aws-v1 replayed against the emulator built from this checkout: 172/184 passed; this check reported [mismatch] under '### elasticbeanstalk'.

Failing check: elasticbeanstalk.e2e-swap-cnames-then-dns-check-flips
  File "check_elasticbeanstalk_e2e_swap_cnames_then_dns_check_flips.py", line 91, in run
    assert dns1["Available"] is False, (
  AssertionError: swapped CNAME prefix 'ebswc1-fc6e98cfa8' reports available even though env2 now uses it: {'Available': True, 'FullyQualifiedCNAME': 'ebswc1-fc6e98cfa8.us-west-2.elasticbeanstalk.com', 'ResponseMetadata': {'HTTPStatusCode': 200, ...}}

Expected (AWS): CheckDNSAvailability on a prefix an existing environment currently answers at -> 200 with Available=false and NO FullyQualifiedCNAME member.
Actual (emulator): 200 with Available=true and FullyQualifiedCNAME = <prefix>.<region>.elasticbeanstalk.com.
(The concrete prefix 'ebswc1-fc6e98cfa8', the region label and the request id are per-run values, not part of the requirement.)

Everything the check asserts before this point passed, which isolates the divergence to the post-swap availability report:
  - both environments reached Ready with distinct CNAMEs;
  - SwapEnvironmentCNAMEs returned its empty result;
  - DescribeEnvironments reported env1 under env2's former CNAME and env2 under env1's former CNAME.

Code evidence: services/.../src/ops/swap_environment_cnam_es.rs lines 230-248 set environment.reserved_cname = None for both sides after exchanging environment.cname, with a comment stating the exchange transfers no reservation; services/.../src/ops/check_dns_availability.rs lines 156-174 derive Available purely from crate::state::environment_reserving_cname_prefix(...) and emit FullyQualifiedCNAME only when Available is true. Together these make a swapped-onto, actively served prefix report as free.
Model evidence: CheckDNSAvailability output Available -> CnameAvailability ('false : The CNAME is not available'), FullyQualifiedCNAME -> DNSCname ('The fully qualified CNAME to reserve when CreateEnvironment is called with the provided prefix'); SwapEnvironmentCNAMEs: 'Swaps the CNAMEs of two environments.'

## Steps to Reproduce
1. git clone the repo and boot the emulator built from this checkout.
2. Replay the behavioral suite (simparity-behavioral-aws-v1), check elasticbeanstalk.e2e-swap-cnames-then-dns-check-flips.
3. Or by hand against the emulator's elasticbeanstalk endpoint: CreateApplication; CreateEnvironment twice under it with distinct CNAMEPrefix values P1 and P2, a valid SolutionStackName and SingleInstance option settings; wait until DescribeEnvironments reports both Status 'Ready'.
4. Confirm the prefixes are held before the swap: CheckDNSAvailability(CNAMEPrefix=P1) -> Available=false, no FullyQualifiedCNAME.
5. SwapEnvironmentCNAMEs(SourceEnvironmentName=env1, DestinationEnvironmentName=env2); poll DescribeEnvironments until each environment reports the other's former CNAME (it does).
6. CheckDNSAvailability(CNAMEPrefix=P1) and CheckDNSAvailability(CNAMEPrefix=P2): the emulator answers Available=true with a FullyQualifiedCNAME for both, though each prefix is the live address of one of the two Ready environments. AWS answers Available=false with the FullyQualifiedCNAME member absent.
7. Follow-on: CreateEnvironment with CNAMEPrefix=P1 is accepted by the emulator instead of being refused with InvalidParameterValue 'DNS name (<cname>) is not available.'
