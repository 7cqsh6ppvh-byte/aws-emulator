Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elasticbeanstalk.e2e-compose-multi-tier-application-environments
Issue-Shape-Id: com.amazonaws.elasticbeanstalk#AWSElasticBeanstalkService
Issue-Key: elasticbeanstalk.e2e-compose-multi-tier-application-environments|run#30|AssertionError|assert composed == {}, (
Issue-Commit: 4d7d625e1dff0f2087d6bed63f66fa9c4872eaca

# Elastic Beanstalk ComposeEnvironments creates and reports environments, but AWS returns an empty Environments list and creates none (1 cause)

> _Note: this issue was identified against the code base at commit `4d7d625e1dff0f2087d6bed63f66fa9c4872eaca`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ComposeEnvironments

## Description
Cause 1 of 1: ComposeEnvironments is implemented as a working group-compose that creates one environment per supplied VersionLabel and echoes them back, where AWS accepts the call, performs no composition, and returns an empty environment list.

AWS: Smithy: ComposeEnvironments(ComposeEnvironmentsMessage{ApplicationName @length 1-100, GroupName @length 1-19, VersionLabels}) -> EnvironmentDescriptionsMessage{Environments: EnvironmentDescriptionsList, NextToken}; modeled errors InsufficientPrivilegesException (403) and TooManyEnvironmentsException (400). The model constrains only the shapes, not the effect, so the effect here is recorded behavior only: against real Elastic Beanstalk, ComposeEnvironments on an application whose application versions each carry a doc-conformant env.yaml manifest (AWSConfigurationTemplateVersion 1.1.0.0, SolutionStack, EnvironmentName, EnvironmentTier, EnvironmentLinks, OptionSettings) succeeds with HTTP 200 and an EnvironmentDescriptionsMessage whose Environments member is EMPTY, and no environment is created — a subsequent DescribeEnvironments(ApplicationName=<app>, EnvironmentNames=[<names the manifests requested>], IncludeDeleted=false) returns an empty Environments list. The grouped-environment compose path is no longer served, so the operation is a successful no-op. The recording's positive control shows this is not an account/solution-stack problem: plain CreateEnvironment on the SAME solution stack and IAM setup reaches Status 'Ready'.

Emulator: ComposeEnvironments returns a non-empty Environments list, one entry per VersionLabel, with EnvironmentName derived from the version label — the replay observed {'front-<group>': 'front-<group>', 'worker-<group>': 'worker-<group>'} for VersionLabels ['front-<group>', 'worker-<group>'] (the <group> suffix is a per-run GroupName value from the request, not part of the requirement; the fixed shape of the divergence is 'one returned EnvironmentDescription per requested VersionLabel' instead of zero). Because those entries are created, the emulator's environment state also holds environments under the manifest-requested names, so the follow-on DescribeEnvironments would report them too.

Why: a client that calls ComposeEnvironments against AWS gets back nothing to wait on and must create its tiers through CreateEnvironment; against the emulator it gets environment descriptions, so it waits on, links, deploys to and tears down environments that would never exist on AWS. The reverse is worse for cleanup: the emulator leaves environments (and their reserved CNAME prefixes and application-version bindings) occupying the application under names AWS leaves free, so a later CreateEnvironment or DeleteApplication behaves differently than it does on AWS. Quota accounting (TooManyEnvironmentsException) and group-name semantics are likewise exercised on a path AWS does not take.

Fix: the ComposeEnvironments handler in the elasticbeanstalk service crate (its operation handler plus the environment-creation it drives in the service's environment state). It must validate ApplicationName/GroupName/VersionLabels per the model, then return HTTP 200 with an EnvironmentDescriptionsMessage carrying an empty Environments list (no NextToken) and must not mutate environment state — no environment created, no CNAME prefix reserved, no events emitted.

Traces: behavioral check elasticbeanstalk.e2e-compose-multi-tier-application-environments (assertion 'composed == {}' at check line 108). No existing open elasticbeanstalk issue covers ComposeEnvironments; the nearest ones (20261121T141417Z-elasticbeanstalk-elastic-beanstalk-control-plane-records-diverge-no-deployment.md, 20261107T192913Z-elasticbeanstalk-elastic-beanstalk-environments-have-no-data-plane-endpointurl.md) concern deployment events and the environment data plane, not this operation.

## Evidence
Expected (recorded AWS): ComposeEnvironments(ApplicationName=<app>, GroupName=<group>, VersionLabels=[<front-version>, <worker-version>]) -> HTTP 200, EnvironmentDescriptionsMessage with Environments = [] (empty), and DescribeEnvironments(ApplicationName=<app>, EnvironmentNames=[<front-env>, <worker-env>], IncludeDeleted=false) -> Environments = [].

Actual (emulator): ComposeEnvironments returned Environments with one description per requested VersionLabel. The replay's mapping of VersionLabel -> EnvironmentName was {'front-s2r4dcca743': 'front-s2r4dcca743', 'worker-s2r4dcca743': 'worker-s2r4dcca743'} (the 's2r...' token is this run's generated GroupName; the requirement is the empty list, not these names).

AssertionError from the check: "ComposeEnvironments reported environments for a doc-conformant two-tier manifest set ({'front-s2r4dcca743': 'front-s2r4dcca743', 'worker-s2r4dcca743': 'worker-s2r4dcca743'}) -- if this stack's ComposeEnvironments support has been restored, this check's contract (asserting the withdrawal) is stale..."

Positive control in the same run: CreateEnvironment on the same solution stack / IAM setup reached Status 'Ready', so the divergence is specific to the ComposeEnvironments manifest path.

## Steps to Reproduce
1. eb.create_application(ApplicationName=<app>).
2. bucket = eb.create_storage_location()['S3Bucket']; stack = a solution stack from eb.list_available_solution_stacks().
3. Upload two application-version bundles whose only content is an env.yaml manifest: one WebServer/Standard tier named 'front+' with EnvironmentLinks {'WORKERQUEUE': 'worker+'}, one Worker/SQS-HTTP tier named 'worker+', both with 'AWSConfigurationTemplateVersion: 1.1.0.0' and 'SolutionStack: <stack>'; register them with eb.create_application_version(VersionLabel='front-<group>' / 'worker-<group>').
4. Confirm the account is healthy: eb.create_environment(ApplicationName=<app>, EnvironmentName=<ctrl>, SolutionStackName=<stack>, OptionSettings=[EnvironmentType=SingleInstance, InstanceType=t3.micro]) reaches Status 'Ready'.
5. resp = eb.compose_environments(ApplicationName=<app>, GroupName=<group>, VersionLabels=['front-<group>', 'worker-<group>']).
6. Observe resp['Environments'] is non-empty (one entry per version label). AWS returns an empty list.
7. eb.describe_environments(ApplicationName=<app>, EnvironmentNames=['front-<group>', 'worker-<group>'], IncludeDeleted=False) must also return an empty Environments list; the emulator has created those environments.
