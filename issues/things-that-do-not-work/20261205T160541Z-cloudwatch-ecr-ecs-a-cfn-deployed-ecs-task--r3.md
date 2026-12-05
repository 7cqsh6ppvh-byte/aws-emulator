Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudwatch__ecr__ecs.deploy-cfn-ecr-repository-policy-restricts-cross-account-pull-rejected
Issue-Key: cloudwatch__ecr__ecs.deploy-cfn-ecr-repository-policy-restricts-cross-account-pull-rejected|run#20|AssertionError|assert (labels[:4] == [account_id, "dkr", "ecr", ctx.region] and len(labels) > 4
Issue-Commit: c0c69dd30b03e55b830ab4b332e3bf6decd0416c

# cloudwatch__ecr__ecs: a CFN-deployed ECS task definition's container image is rewritten to the emulator's bare host:port, losing the <account>.dkr.ecr.<region> registry authority

> _Note: this issue was identified against the code base at commit `c0c69dd30b03e55b830ab4b332e3bf6decd0416c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeTaskDefinition

## Description
One net-new root cause.

Cause 1 of 1: a container image URI that a CloudFormation stack declares for AWS::ECS::TaskDefinition is not preserved — the registry authority is replaced by the emulator's listener host:port, so the stored/served image string carries no account id, no `dkr.ecr` label and no region. Failing check: cloudwatch__ecr__ecs.deploy-cfn-ecr-repository-policy-restricts-cross-account-pull-rejected.

AWS: Smithy (ECS) ContainerDefinition.image — "The image used to start a container. This string is passed directly to the Docker daemon... Images in Amazon ECR repositories can be specified by either using the full registry/repository:tag or registry/repository@digest. For example, 012345678910.dkr.ecr.<region-name>.amazonaws.com/<repository-name>:latest". AWS stores the image string exactly as registered and RegisterTaskDefinition/DescribeTaskDefinition echo it verbatim; nothing in the model permits the service to rewrite the registry host. The stack here declares the image through Fn::Sub as `${AWS::AccountId}.dkr.ecr.${AWS::Region}.amazonaws.com/<repo>:latest`, and CloudFormation resolves the AWS::AccountId / AWS::Region pseudo-parameters before handing the resolved string to ECS. So DescribeTaskDefinition(taskDefinition=<family>) must return containerDefinitions[0].image whose host is `<caller-account-id>.dkr.ecr.<request-region>.<registry-domain>` — the first four dot-separated labels being the caller's 12-digit account id, the literal `dkr`, the literal `ecr`, and the request's region, followed by at least one further non-empty domain label — and whose path is `<repo>:latest` (the repository name from the template and the tag from the template).

Emulator: DescribeTaskDefinition returns an image whose whole registry authority has been replaced by the emulator's bare listener address, e.g. `127.0.0.1:35877/<repo>:latest`. The host is a single IP-literal:port with no `dkr`/`ecr` labels, no account id and no region; only the `<repo>:latest` path survives. The check asserts the four leading labels and fails: "AssertionError: expected task def image <account-id>.dkr.ecr.<region>.<domain>/<repo>:latest, got '127.0.0.1:35877/<repo>:latest'". (The host and port shown are this run's listener and are not themselves the requirement; the requirement is the label structure of the authority.)

Why: a client that reads back a task definition to learn which registry and account a container is pulled from gets an answer that parses as a bare host:port registry. Parsing `<account>.dkr.ecr.<region>` out of the image — the normal way tooling derives the registry id and region for `ecr get-login-password`, for cross-account pull checks, or for matching the task definition against an ECR repository policy scoped by aws:PrincipalAccount — yields nothing. Deployment tooling and drift/compare logic that round-trips the template value against the registered value sees a value it never asked for, and any cross-account-pull reasoning built on the image's account id silently loses its subject. It also means the resolved Fn::Sub value a stack committed is not what the service reports.

Fix: the AWS::ECS::TaskDefinition CloudFormation handler and the ECS RegisterTaskDefinition handler/state for containerDefinitions[].image — the image string must be persisted and served exactly as submitted (after CFN intrinsic resolution), with no substitution of a local registry address. If the emulator needs a locally reachable registry for pulls, that mapping belongs in the pull path, not in the value RegisterTaskDefinition stores or DescribeTaskDefinition returns. Related open issues report the sibling defect on ECR's own published URIs (20261124T024116Z-ecr-repositoryuri-is-served-as-the-emulator-s.md, 20261129T200734Z-ecr-repositoryuri-is-published-on-the-unserved-localhost.md, 20261124T024116Z-cloudformation-cloudwatch-ecr-ecs-elbv2-logs-a-repository.md) — none of them covers the task definition's image member, which is this issue.

Traces: cloudwatch__ecr__ecs.deploy-cfn-ecr-repository-policy-restricts-cross-account-pull-rejected (assertion at check line 97, after _deploy_cfn of a two-resource AWS::ECR::Repository + AWS::ECS::TaskDefinition stack).

## Evidence
Failing check: cloudwatch__ecr__ecs.deploy-cfn-ecr-repository-policy-restricts-cross-account-pull-rejected [mismatch]

Request sequence: CreateStack with Resources = {Repository: AWS::ECR::Repository(RepositoryName=<repo>, RepositoryPolicyText=<policy>), TaskDefinition: AWS::ECS::TaskDefinition(Family=<family>, ContainerDefinitions=[{Name: app, Memory: 128, Image: {"Fn::Sub": "${AWS::AccountId}.dkr.ecr.${AWS::Region}.amazonaws.com/<repo>:latest"}}])}, stack reaches CREATE_COMPLETE, then ecs.describe_task_definition(taskDefinition=<family>).

Expected (AWS): taskDefinition.containerDefinitions[0].image == "<caller-account-id>.dkr.ecr.<region>.<registry-domain>/<repo>:latest" — host.split('.')[:4] == [account_id, "dkr", "ecr", region], at least one further non-empty label, path == "<repo>:latest".

Actual (emulator): taskDefinition.containerDefinitions[0].image == "127.0.0.1:35877/<repo>:latest" — host is the emulator's listener address:port; no account id, no dkr/ecr labels, no region.

Harness output:
  File "check_cloudwatch__ecr__ecs_deploy_cfn_ecr_repository_policy_restricts_cross_account_pull_rejected.py", line 97, in run
    assert (labels[:4] == [account_id, "dkr", "ecr", ctx.region] and len(labels) > 4
  AssertionError: expected task def image 000000000000.dkr.ecr.us-west-2.<domain>/sim2real-xsvc-repo-d15338ec75af:latest, got '127.0.0.1:35877/sim2real-xsvc-repo-d15338ec75af:latest'

(The account id, repo suffix, host and port above are this run's values; the requirement is the authority's label structure, not these literals.)

## Steps to Reproduce
1. sts.get_caller_identity() -> note Account.
2. cloudformation CreateStack with a template containing:
   - Repository: AWS::ECR::Repository with RepositoryName=<repo> and any RepositoryPolicyText.
   - TaskDefinition: AWS::ECS::TaskDefinition, DependsOn Repository, Family=<family>, ContainerDefinitions=[{"Name":"app","Memory":128,"Image":{"Fn::Sub":"${AWS::AccountId}.dkr.ecr.${AWS::Region}.amazonaws.com/<repo>:latest"}}].
3. Wait for CREATE_COMPLETE.
4. ecs.describe_task_definition(taskDefinition="<family>") and read taskDefinition.containerDefinitions[0].image.
5. Split the value at the first '/': the host part is the emulator's bare "<ip>:<port>" instead of "<account-id>.dkr.ecr.<region>.<domain>"; the first four dot-separated labels are not [<account-id>, "dkr", "ecr", <region>].

Replay: run behavioral check cloudwatch__ecr__ecs.deploy-cfn-ecr-repository-policy-restricts-cross-account-pull-rejected.
