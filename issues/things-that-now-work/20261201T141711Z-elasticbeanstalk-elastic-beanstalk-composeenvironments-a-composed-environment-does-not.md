Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elasticbeanstalk.e2e-compose-swap-cnames-traffic-consequence
Issue-Shape-Id: com.amazonaws.elasticbeanstalk#AWSElasticBeanstalkService
Issue-Key: elasticbeanstalk.e2e-compose-swap-cnames-traffic-consequence|_wait_until#19|Timeout|time.sleep(interval_s)
Issue-Commit: 018e003d652017986d0cb289c60a0ab4e5ad2628

# Elastic Beanstalk ComposeEnvironments: a composed environment does not exist when the call answers and appears only when a later call looks, and the manifest's CName prefix is ignored (2 causes)

> _Note: this issue was identified against the code base at commit `018e003d652017986d0cb289c60a0ab4e5ad2628`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ComposeEnvironments

## Description
Two net-new root causes on the ComposeEnvironments path, both grounded in the failing check elasticbeanstalk.e2e-compose-swap-cnames-traffic-consequence, which the replay did NOT report as owned by any open issue and did not mark ALREADY FILED. The open issues 20261124T063442Z-elasticbeanstalk-elastic-beanstalk-environment-cname-is-published-as-host.md, 20261128T223121Z-elasticbeanstalk-elastic-beanstalk-describeenvironments-returns-cname-and-endpointurl-as.md and 20261107T192913Z-elasticbeanstalk-elastic-beanstalk-environments-have-no-data-plane-endpointurl.md describe neighbouring Elastic Beanstalk CNAME/data-plane divergences and are named here for CONTEXT ONLY, not as cover: neither of them carries this check's replay key, and neither is about WHEN a composed environment comes into existence.

Cause 1 of 2 (failing check: elasticbeanstalk.e2e-compose-swap-cnames-traffic-consequence): a composed environment does not exist at the instant ComposeEnvironments answers, and is not brought into existence by elapsed time either — it is written only when some LATER request happens to observe its due instant, and only from that observation does it start its Launching -> Ready span. So a client that composes a group and then describes it is told the group does not exist, and how long the environment stays invisible is decided by the client's own poll cadence rather than by the service.

AWS: Smithy models ComposeEnvironments with input ComposeEnvironmentsMessage{ApplicationName @length 1..100, GroupName @length 1..19, VersionLabels} and output EnvironmentDescriptionsMessage{Environments: EnvironmentDescriptionsList, NextToken}, errors InsufficientPrivilegesException (403) and TooManyEnvironmentsException (400); the operation "creates or updates a group of environments that each run a separate component of a single application", where "the name of each environment and other required information must be included in the source bundles in an environment manifest named env.yaml". The environments are created BY that call — which is why its output shape is a list of environment descriptions. For what a client observes next this is recorded behavior only: once the call has answered 200, DescribeEnvironments(EnvironmentNames=[<the EnvironmentName each composed manifest declares>]) reports one environment per composed manifest immediately, each one Launching and then moving to Ready on the service's own clock, after which SwapEnvironmentCNAMEs exchanges the two published CNAMEs. No status code, error code or error message diverges in this cause: 200 and the response shape are correct — WHEN the composed environment becomes observable is what diverges.

Emulator: the call answers 200 (with an empty Environments list for a first composition) and records a PendingComposition due one STATUS_TRANSITION_SPAN later (src/ops/compose_environments.rs -> crate::state::begin_composition; src/state.rs STATUS_TRANSITION_SPAN = 3s). Nothing carries that composition out when it comes due: materialize_due_compositions only runs inside a subsequent request, and the environment it then writes is created at THAT moment as Launching with a further span owed before Ready. In the replay the check composed two environments from two PROCESSED versions, then polled DescribeEnvironments(EnvironmentNames=[<env-a>,<env-b>]) for both Status == 'Ready': the first poll was answered with an empty Environments list, the next poll created them and reported them freshly Launching, and the check never observed both Ready — it was killed at the harness cap with "Check timed out after 60.0s", so the SwapEnvironmentCNAMEs exchange the check exists to exercise was never reached. The environment names and CNAME hosts in that run are per-run values; the requirement is that a composed environment is observable (as Launching) once the composing call has answered, and that its move to Ready is timed from the composition rather than from whenever a client next calls.

Why: a client that drives a group of environments through ComposeEnvironments cannot find the environments it just composed — DescribeEnvironments reports nothing under the manifest-declared names, which is indistinguishable from "the composition did nothing". Every downstream step (waiting for Ready, swapping CNAMEs, deploying, terminating the group) is gated on that read, so group-based tooling either reports a phantom failure or waits an extra full poll interval per transition for an environment AWS has already created; a client polling on a slow cadence sees the environment appear arbitrarily late, because existence depends on its own traffic.

Fix: the ComposeEnvironments handler together with the composition clock in this service's state — the composed environment must be written so that it exists (Launching) by the time the composing call answers, or at the very latest be materialized against elapsed time rather than only when a later request happens to look at the store, and its Launching -> Ready span must be timed from the composition rather than restarted from the observation that materialized it.

Traces: elasticbeanstalk.e2e-compose-swap-cnames-traffic-consequence. Code read while diagnosing: services/service-com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice/src/ops/compose_environments.rs (the begin_composition branch, ~line 493), src/state/composed_environments.rs (begin_composition ~line 263, materialize_due_compositions ~line 344), src/state.rs:148 (STATUS_TRANSITION_SPAN).

Cause 2 of 2 (same failing check: elasticbeanstalk.e2e-compose-swap-cnames-traffic-consequence): the environment manifest's CName member is ignored, so a composed environment is not published under the CNAME prefix its own env.yaml declares.

AWS: Elastic Beanstalk's Environment Manifest (env.yaml) reference declares CName beside AWSConfigurationTemplateVersion, EnvironmentName, SolutionStack, EnvironmentTier, OptionSettings and EnvironmentLinks (documented example line `CName: front-A08G28LG+`), and a composed environment takes that prefix — with a trailing '+' completed by the request's GroupName exactly as EnvironmentName is. The published address a client then reads back is recorded behavior only; the requirement is that the prefix a composed environment holds is the one its manifest declared, so CheckDNSAvailability reports that prefix taken and the prefix in the published CNAME is the declared one.

Emulator: the manifest reader in src/state/composed_environments.rs parses only EnvironmentName, SolutionStack, EnvironmentTier, OptionSettings and EnvironmentLinks — there is no CName member at all — and the composition then states "A manifest declares no CNAME prefix, so a composed environment gets the generated one every launch that names none gets" and calls launch_cname_prefix(..., None). So the declared prefix is dropped on the floor: the environment is published under a generated prefix and the prefix the caller declared stays reportable as available.

Why: a client that pins its environments' addresses in the manifest (the documented way to do it for a group, since ComposeEnvironments takes no CNAMEPrefix of its own) gets addresses it did not choose and cannot predict, so pre-provisioned DNS, health checks and blue/green swap scripts written against the declared prefixes all point at nothing, and CheckDNSAvailability still reports those prefixes free while environments are running.

Fix: the environment-manifest reader and the composition launch in this service's state — the manifest's CName must be parsed (including the '+' group-name completion already implemented for EnvironmentName) and carried into the composed launch's CNAME prefix instead of generating one.

Traces: elasticbeanstalk.e2e-compose-swap-cnames-traffic-consequence (its env.yaml declares `CName: <prefix>` for each of the two composed environments, and the post-compose expectations rest on the prefixes those manifests named). Code: services/service-com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice/src/state/composed_environments.rs (manifest member constants ~lines 54-77; the generated-prefix comment and launch_cname_prefix call ~lines 424-426).

## Evidence
Failing check: [mismatch] elasticbeanstalk.e2e-compose-swap-cnames-traffic-consequence — Error: Check timed out after 60.0s.

What the check does (verbatim from the replayed source): create_application; create_storage_location; for each of two version labels put a zip containing ONLY an env.yaml manifest (AWSConfigurationTemplateVersion 1.1.0.0, SolutionStack from ListAvailableSolutionStacks, EnvironmentName: <env>, CName: <prefix>, OptionSettings with aws:elasticbeanstalk:environment/EnvironmentType=SingleInstance [+ServiceRole] and aws:autoscaling:launchconfiguration/IamInstanceProfile) and CreateApplicationVersion(Process=True), polling until Status is PROCESSED; then
  eb.compose_environments(ApplicationName=<app>, VersionLabels=[<label-a>,<label-b>])   # no GroupName: neither manifest name ends in '+'
  _wait_until(describe_environments(EnvironmentNames=[<env-a>,<env-b>]), both Status == 'Ready', timeout_s=1800, interval_s=20)
  eb.swap_environment_cnames(SourceEnvironmentName=<env-a>, DestinationEnvironmentName=<env-b>)
  _wait_until(... until envs[<env-a>].CNAME == <cname-b0> and envs[<env-b>].CNAME == <cname-a0>, timeout_s=180)

Cause 1 — expected (AWS, recorded): ComposeEnvironments -> HTTP 200; DescribeEnvironments(EnvironmentNames=[<env-a>,<env-b>]) immediately afterwards -> two Environments, Status 'Launching', moving to 'Ready' on the service's clock without any further client call being needed to make them exist.
Cause 1 — actual (emulator): ComposeEnvironments -> HTTP 200 with Environments == []; the first DescribeEnvironments after it -> Environments == [] (the composition is still only a PendingComposition, due one STATUS_TRANSITION_SPAN later); the NEXT DescribeEnvironments is what creates them, reporting them as freshly 'Launching' with another span still owed before 'Ready'. The check's 'both Ready' predicate is therefore not satisfied on the poll after the one that materialized them, and the run is cut off: "Check timed out after 60.0s". No post-compose assertion and no part of the SwapEnvironmentCNAMEs exchange is ever evaluated.
  Emulator code that shows the deferral: src/ops/compose_environments.rs -> `store.begin_composition(crate::state::ComposedEnvironmentWrite{...})`; src/state/composed_environments.rs -> `begin_composition` pushes `PendingComposition{ due_at: Instant::now() + STATUS_TRANSITION_SPAN, .. }` and `materialize_due_compositions(at)` is only reached from inside a later request; the record it then writes is `Environment::launching(..)` (src/state/environment_launch.rs), i.e. status 'Launching' with `pending_status: PendingStatus::launch_completion(..)` owing a further STATUS_TRANSITION_SPAN, and `cname: String::new()` until that completes.

Cause 2 — expected (AWS): each composed environment is published under the CNAME prefix its own env.yaml declared via `CName:` (documented env.yaml member; the '+' form is completed by GroupName as EnvironmentName is), so the prefix in the published CNAME is the declared one and CheckDNSAvailability reports that prefix as taken.
Cause 2 — actual (emulator): the manifest's CName is never read. src/state/composed_environments.rs declares manifest members for EnvironmentName, SolutionStack, EnvironmentTier, OptionSettings and EnvironmentLinks only, and the composition states "A manifest declares no CNAME prefix, so a composed environment gets the generated one every launch that names none gets" before calling `launch_cname_prefix(self, region, environment_name, &environment_id, None)` — the declared prefix is discarded and a generated prefix is published instead.

No status code or error code diverges in either cause: both are 200 paths. The environment names, version labels, CNAME prefixes and published hosts in this run are per-run values that fill the template and are not themselves requirements.

## Steps to Reproduce
1. eb.create_application(ApplicationName=APP).
2. bucket = eb.create_storage_location()['S3Bucket']; stack = a Node.js (non-Docker) entry from eb.list_available_solution_stacks().
3. Create an EC2 instance profile + role and an elasticbeanstalk service role via IAM (any usable pair).
4. Build two zips, each containing ONLY an env.yaml:
     AWSConfigurationTemplateVersion: 1.1.0.0
     SolutionStack: <stack>
     EnvironmentName: <env-a>            (and <env-b> in the second)
     CName: <prefix-a>                   (and <prefix-b> in the second)
     OptionSettings:
       aws:elasticbeanstalk:environment: {EnvironmentType: SingleInstance, ServiceRole: <svc-role>}
       aws:autoscaling:launchconfiguration: {IamInstanceProfile: <profile>}
   s3.put_object each zip into that bucket.
5. For each: eb.create_application_version(ApplicationName=APP, VersionLabel=<label>, SourceBundle={S3Bucket,S3Key}, Process=True); poll eb.describe_application_versions until Status is PROCESSED (both reach PROCESSED).
6. resp = eb.compose_environments(ApplicationName=APP, VersionLabels=[<label-a>,<label-b>])  -> HTTP 200.
7. IMMEDIATELY call eb.describe_environments(EnvironmentNames=[<env-a>,<env-b>]).
   -> AWS: two Environments, Status 'Launching'.
   -> emulator: Environments == [] (cause 1). Call it again after a pause: only now are the two environments created, reported as 'Launching' with a further span owed before 'Ready'; a client polling on a 20s cadence therefore needs three polls before both are 'Ready'.
8. Once both report 'Ready', read their CNAMEs.
   -> AWS: each CNAME carries the prefix that environment's manifest declared in `CName:`.
   -> emulator: each CNAME carries a generated prefix; eb.check_dns_availability(CNAMEPrefix=<prefix-a>) still reports the declared prefix as available (cause 2).
9. eb.swap_environment_cnames(SourceEnvironmentName=<env-a>, DestinationEnvironmentName=<env-b>) and poll describe_environments until the two CNAMEs have traded places — in the replay the run never gets this far: it is killed at the harness cap while still waiting for step 7 to yield two Ready environments.
