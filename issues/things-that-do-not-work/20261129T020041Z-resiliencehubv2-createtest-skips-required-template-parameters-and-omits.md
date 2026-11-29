Issue-Source: trace-sweep-divergence
Issue-Trace: resiliencehubv2-test-configuration-errors
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: resiliencehubv2-test-configuration-errors resiliencehubv2-test-sources-filter-and-partial-removal
Issue-Shape-Id: com.amazonaws.resiliencehubv2#NGRHServiceCore
Issue-Key: resiliencehubv2|CreateTest|4xx->2xx|$.message
Issue-Key: resiliencehubv2|CreateTest|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: resiliencehubv2|CreateTest|4xx->2xx|status
Issue-Key: resiliencehubv2|CreateTest|2xx->2xx|$.test.actions
Issue-Key: resiliencehubv2|CreateTest|2xx->2xx|$.test.roleName
Issue-Commit: 88c4bacf47b67d18a963cd737a089cffb54f9d8c

# resiliencehubv2 CreateTest skips required template parameters and omits the template's fault actions and the test's execution role

> _Note: this issue was identified against the code base at commit `88c4bacf47b67d18a963cd737a089cffb54f9d8c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateTest

## Description
TWO net-new root causes in resiliencehubv2 CreateTest: a create that states no `parameters` map at all is accepted although the configured template declares a REQUIRED parameter, and the created `Test` body omits two members AWS reports. This bundle contains 2 causes (Cause 1 of 2 .. Cause 2 of 2); a fixer must close BOTH and must re-replay BOTH fixture steps named under Traces, not only the representative step in the front matter.

Related open issue: 20261125T185751Z-resiliencehubv2-createtest-refuses-with-a-blanket-multi-az.md owns the CreateTest steps task#3, task#5 and task#6 of this same fixture (its replay key covers task#5, which this replay reports as OWNED and which is therefore NOT part of this issue). Its cause 2 described the task#4 step as it behaved when CreateTest refused everything with a blanket multi-AZ RTO ValidationException; the emulator now does the OPPOSITE on that step — it answers 200 and creates the test — so this is a different divergence cluster (status=400->200) that the open issue's replay key does not cover and whose fix is in a different place (the parameter-schema check, not the precondition check).

Cause 1 of 2: a CreateTest that supplies NO `parameters` map is created even though the template declares a required parameter (fixture resiliencehubv2-test-configuration-errors, step task#4).
AWS: Smithy CreateTest (POST /v2/create-test, success 200) takes `parameters` -> TestParameters (map, @length max 20, key ParameterKey @length 1..256 @pattern ^[\w.-]+$, value StringList @length max 10) and models ValidationException (@error client, httpError 400, members message/reason/fieldList); TestTemplate$parameters is "The parameters the test template accepts" and TestTemplateParameter$required "Indicates whether the parameter is required". The recorded response for a create whose template declares a required parameter the request does not supply is HTTP 400 with an x-amzn-errortype header for that error class and body message "The 'region' parameter is required." — the FIXED text is "The '" ... "' parameter is required." and the single VARIABLE part is the missing parameter's key, taken from the configured template's parameter schema (the recording's `region` is that template's required key, not a literal of the rule). A required parameter is required of the request as a whole, so a request that omits the parameters map entirely omits it too.
Emulator: the call answers HTTP 200 and stores a test — no error body at all (replay: "status: expected 400, got 200 / $.message: missing / $headers.x-amzn-errortype: missing"). The required-parameter check exists and is correctly worded, but it is unreachable for this request: services/service-com-amazonaws-resiliencehubv2-ngrhservicecore/src/state/test_templates.rs:204 opens parameter_rejection with `let supplied = parameters?;`, so an ABSENT map short-circuits the whole function (including the required-key loop at lines 252-259) and returns None. That early return is right for UpdateTest, where an absent map means "leave the stored map alone", but for a CREATE an absent map means no values were supplied and every required parameter is missing.
Why: a client that forgets a required parameter is told the test was created. It then holds a test configured with nothing the template needs — so the negative path the client is written for (400 ValidationException naming the missing key) never runs, remediation never happens, and the emulator's state contains a test AWS would never have created, which every later read, run and listing then reports.
Fix: CreateTest's input validation — the required-parameter reading in src/state/test_templates.rs parameter_rejection must run for a create even when `parameters` is absent (e.g. validate against an empty map for a create, keeping the "absent means unchanged" semantics only for UpdateTest), so the existing refusal "The '<parameterKey>' parameter is required." (400 ValidationException) is raised before anything is minted in src/ops/create_test.rs:200-203.
Traces: resiliencehubv2-test-configuration-errors#task#4.

Cause 2 of 2: the created `Test` omits `actions` and `roleName` (fixture resiliencehubv2-test-sources-filter-and-partial-removal, step setup#6).
AWS: Smithy CreateTest returns the @required `test` (shape Test). Test$actions targets TestActionList of TestAction (@required actionId, @required resourceType, optional description), documented "The fault actions the test runs"; Test$roleName targets IamRoleName (@length 1..576, @pattern ^([A-Za-z0-9_+=,.@\-]+/)*[A-Za-z0-9_+=,.@\-]+$), documented "The name of the IAM execution role used to run the test". The actions a test runs are the configured template's own fault actions, so for their CONTENT this is recorded behavior only — service-owned static catalog data, identical in every environment: the dependency-validation template's test reports actionId 'aws:ssm:send-command' / resourceType 'AWS::EC2::Instance' / description 'Drops traffic from EC2 instances to the selected dependencies.', actionId 'aws:ecs:task-network-packet-loss' / 'AWS::ECS::Task' / 'Drops traffic from ECS tasks to the selected dependencies.', and actionId 'aws:eks:pod-network-packet-loss' / 'AWS::EKS::Pod' / 'Drops traffic from EKS pods to the selected dependencies.', in that order. The recorded response also reports roleName for the created test, i.e. the execution role the test will run with.
Emulator: the call answers 200 but the body has neither member (replay: "$.test.actions: missing ... got None" and "$.test.roleName: missing (expected 'TestRoleDependencyValidation', got None)" — that role NAME is the per-run value filling the member, not part of the requirement). `actions` is hard-coded absent: src/state/service_tests.rs:101-107 (TestRecord::to_test sets `actions: None`, documented "this service's template catalog publishes none to derive them from") and the catalog rows in src/state.rs:999-1037 (TestTemplateCatalogEntry) declare no fault actions at all, which also makes src/state/test_templates.rs:294-307 (to_test_template) report TestTemplate$actions absent. `roleName` is only ever echoed from the request (src/ops/create_test.rs:242 stores input.role_name; to_test passes it straight through at src/state/service_tests.rs:110), so the member is absent in the recorded flow. Hypothesis: AWS resolves the test's execution role rather than only echoing a stated one (defaulting it for the configured template/service when CreateTest states none); whichever path applies, the created Test must report the execution role it will run with.
Why: `actions` is what tells a client, a console view or an approval workflow WHICH faults the test will inject and against which resource types — a test body with no actions reads as a test that does nothing, and any flow that renders, diffs or gates on the action set gets an empty answer from GetTest and ListTests too (the same projection serves them). A missing `roleName` hides which IAM role the run will assume, so permission pre-checks and least-privilege review have nothing to read.
Fix: the test-template catalog and the Test/TestTemplate projections — add each catalog row's published fault actions to TestTemplateCatalogEntry in src/state.rs and project them in src/state/service_tests.rs TestRecord::to_test (and src/state/test_templates.rs to_test_template for the template read), and resolve the created test's execution role in the CreateTest handler so Test$roleName reports the role the test runs with rather than only a value the request restated.
Traces: resiliencehubv2-test-sources-filter-and-partial-removal#setup#6.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up=true (/__admin/health 200, the data listener accepts), 15 fixtures replayed, 155 steps — 122 passed, 26 mismatched, 7 blocked, score 78.7%, bootstrap_signal=false, 5 divergence clusters. The two clusters below carry no stub_path and no owned_by (the third CreateTest cluster, resiliencehubv2-test-configuration-errors#task#5, IS owned by 20261125T185751Z and is excluded from this issue).

Cause 1 — fixture resiliencehubv2-test-configuration-errors, step task#4, operation CreateTest, verdict mismatch, expected_status 400 / actual_status 200:
  divergence_key: service=resiliencehubv2|CreateTest|status=400->200|keys=$.message,$headers.x-amzn-errortype,status
  Expected (AWS recording): HTTP 400, x-amzn-errortype present for the error class, $.message = "The 'region' parameter is required."
  Actual (emulator): HTTP 200 with a created test; replay detail: "status: expected 400, got 200 / $.message: missing (expected \"The 'region' parameter is required.\", got None) / $headers.x-amzn-errortype: missing (expected '<shaped-not-asserted>', got None)".
  Source: src/state/test_templates.rs:200-261 — parameter_rejection begins `let supplied = parameters?;` (line 204), so an absent map returns None before the required-key loop at lines 252-259 (`The '{}' parameter is required.`) ever runs. The dependency-validation row declares region as its one required parameter: src/state.rs:948-972 (DEPENDENCY_VALIDATION_PARAMETERS, `required: true` at line 969). Call site: src/ops/create_test.rs:200-203.

Cause 2 — fixture resiliencehubv2-test-sources-filter-and-partial-removal, step setup#6, operation CreateTest, verdict mismatch, expected_status 200 / actual_status 200:
  divergence_key: service=resiliencehubv2|CreateTest|status=200->200|keys=$.test.actions,$.test.roleName
  Expected (AWS recording): $.test.actions = [{actionId 'aws:ssm:send-command', description 'Drops traffic from EC2 instances to the selected dependencies.', resourceType 'AWS::EC2::Instance'}, {actionId 'aws:ecs:task-network-packet-loss', description 'Drops traffic from ECS tasks to the selected dependencies.', resourceType 'AWS::ECS::Task'}, {actionId 'aws:eks:pod-network-packet-loss', description 'Drops traffic from EKS pods to the selected dependencies.', resourceType 'AWS::EKS::Pod'}]; $.test.roleName = the test's execution role (the recording's 'TestRoleDependencyValidation' is that run's role name).
  Actual (emulator): both members absent; replay detail: "$.test.actions: missing (expected [...the three actions above...], got None) / $.test.roleName: missing (expected 'TestRoleDependencyValidation', got None)".
  Source: src/state/service_tests.rs:97-119 (to_test: `actions: None`, `role_name: self.role_name.clone()`); src/state.rs:999-1037 (TEST_TEMPLATE_CATALOG rows carry no actions field); src/state/test_templates.rs:294-307 (to_test_template: `actions: None`).
  The same expected action list appears in the OWNED task#5 cluster of fixture resiliencehubv2-test-configuration-errors, confirming it is fixed template content rather than a per-run value.

Model evidence (services/service-com-amazonaws-resiliencehubv2-ngrhservicecore/smithy-model/com-amazonaws-resiliencehubv2-ngrhservicecore.json, service NGRHServiceCore, sdkId resiliencehubv2, protocol restJson1): CreateTest POST /v2/create-test, success 200, output @required test:Test; errors AccessDeniedException(403), ConflictException(409), InternalServerException(500), ResourceNotFoundException(404), ValidationException(400); input serviceArn (@required Arn), testTemplateArn (@required ServiceOwnedArn), parameters:TestParameters (map @length max 20), roleName:IamRoleName, stopConditions, loggingConfiguration. Test members: @required testId/testTemplateArn/serviceArn/name/totalTestRuns/successfulTestRuns/creationTime, plus actions:TestActionList (TestAction = @required actionId, @required resourceType, description), roleName:IamRoleName, parameters:TestParameters, stopConditions, loggingConfiguration. ValidationException carries message/reason/fieldList.

## Steps to Reproduce
Prerequisites: clone the repo, build and boot the emulator from this checkout, point an AWS SDK client for resiliencehubv2 at it. For both causes first create the parent service: iam.create_role(RoleName=<role>, AssumeRolePolicyDocument=<trust policy allowing resiliencehub.amazonaws.com to sts:AssumeRole>), then CreateService(name=<unique>, regions=[<region>], permissionModel={"invokerRoleName": <role>}) -> serviceArn.

Cause 1 (resiliencehubv2-test-configuration-errors#task#4):
1. CreateTest(serviceArn=<serviceArn>, testTemplateArn='arn:aws:resiliencehub:<region>:aws:test-template/aws-dependency-validation:rtdep001') with NO parameters member at all (the template declares `region` as required).
   Expected: HTTP 400 ValidationException, x-amzn-errortype for the error class, message "The 'region' parameter is required."
   Actual: HTTP 200 and a created test, with no error body.
2. Equivalently, send a parameters map that omits the required key — that path IS refused correctly today, which isolates the fault to the absent-map short-circuit.

Cause 2 (resiliencehubv2-test-sources-filter-and-partial-removal#setup#6):
1. CreateTest(serviceArn=<serviceArn>, testTemplateArn='arn:aws:resiliencehub:<region>:aws:test-template/aws-dependency-validation:rtdep001', parameters={'duration': ['15'], 'region': ['<region>']}, roleName=<the test execution role>).
2. Read the 200 response's test object (and GetTest on the returned testId).
   Expected: test.actions = the template's three fault actions (aws:ssm:send-command / AWS::EC2::Instance, aws:ecs:task-network-packet-loss / AWS::ECS::Task, aws:eks:pod-network-packet-loss / AWS::EKS::Pod, each with its published description), and test.roleName = the execution role the test runs with.
   Actual: both members absent from the body.

Re-replay BOTH steps named above (resiliencehubv2-test-configuration-errors#task#4 and resiliencehubv2-test-sources-filter-and-partial-removal#setup#6) to confirm the fix.
