Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-ibp-traj-launch-template-from-failed-ami-poll
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-ibp-traj-launch-template-from-failed-ami-poll
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|CreateLaunchTemplate|2xx->4xx|status
Issue-Related: 20261121T084716Z-ec2-createlaunchtemplate-refuses-a-network-interface-spec-without.md
Issue-Commit: c40a4c08d281528f5647c12fa3f7e5ef1aae1a1f

# ec2 CreateLaunchTemplate refuses a valid launch-template create with HTTP 400

> _Note: this issue was identified against the code base at commit `c40a4c08d281528f5647c12fa3f7e5ef1aae1a1f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateLaunchTemplate

## Description
Cause 1 of 1: a CreateLaunchTemplate call that AWS accepts is refused by the emulator with HTTP 400 and no response body.

AWS: Smithy: CreateLaunchTemplate input requires LaunchTemplateName (String) and LaunchTemplateData (RequestLaunchTemplateData); VersionDescription is @length(min 0, max 255); ClientToken is an @idempotencyToken; DryRun is optional. The operation declares NO errors in the model, and its output is LaunchTemplate plus an optional Warning member (xmlName 'warning') - i.e. AWS's own channel for reporting questionable launch-template DATA is a non-fatal warning in a 200 response, not a refusal. For a well-formed create AWS answers HTTP 200 with $.CreateLaunchTemplateResponse.launchTemplate carrying launchTemplateId, launchTemplateName echoed from the request, createTime, createdBy (the caller's ARN), defaultVersionNumber '1', latestVersionNumber '1' and operator.managed 'false'. Recorded behavior: that is exactly the 200 body this step records for the template name the request supplies.
Emulator: answers HTTP 400 and emits no CreateLaunchTemplateResponse element at all, so the launch template is never created and no version 1 exists.
Hypothesis: the step runs after an earlier AMI-polling step in the same trajectory failed, and the request's LaunchTemplateData names that ImageId; the emulator appears to resolve and validate ImageId (and/or other referenced resources) inside LaunchTemplateData at create time and refuse when it cannot resolve them. AWS does not reject a create for that - unresolvable or odd launch-template data is reported through the optional Warning member of a 200 response.
Why: a client that builds a launch template and then launches from it (RunInstances with LaunchTemplate, or an Auto Scaling group that references the template) gets a hard 400 at the first call and the whole workflow stops; worse, the failure depends on unrelated earlier state, so the same create succeeds or fails depending on history. Any orchestration that creates templates up front before the AMI exists cannot run at all.
Fix: the CreateLaunchTemplate handler and its request validation - accept the create and persist the template with defaultVersionNumber/latestVersionNumber 1, moving any launch-template-data objection into the output's Warning member instead of a 4xx refusal.
Traces: ec2-ibp-traj-launch-template-from-failed-ami-poll#task#7.

No open issue carries this step's replay key (the replay report reports owned_by=[] and stub_path="" for this cluster), so it is net-new.

## Evidence
Replay of trace set simparity-wire-aws-v1, fixture ec2-ibp-traj-launch-template-from-failed-ami-poll, step task#7, operation CreateLaunchTemplate.

Expected status 200, actual status 400.
Divergence detail as reported by the replay:
  status: expected 200, got 400
  $.CreateLaunchTemplateResponse: missing (expected {'requestId': '<shaped-not-asserted>', 'launchTemplate': {'createTime': '<shaped-not-asserted>', 'createdBy': 'arn:aws:iam::000000000000:user/emulator', 'defaultVersionNumber': '1', 'latestVersionNumber': '1', 'launchTemplateId': '<shaped-not-asserted>', 'launchTemplateName': '<the LaunchTemplateName from the request>', 'operator': {'managed': 'false'}}}, got None)

(requestId, createTime and launchTemplateId are per-run values and are not asserted; launchTemplateName is echoed from the request. The emulator returned no response element for the operation, so no error code is captured in the cluster detail - the refusal is visible only as the 400 plus the absent CreateLaunchTemplateResponse.)

Smithy (services/service-com-amazonaws-ec2-amazonec2): CreateLaunchTemplate errors = [] ; output = {LaunchTemplate (xmlName launchTemplate), Warning (xmlName warning)}.

## Steps to Reproduce
1. Boot the emulator from this checkout.
2. Replay fixture ec2-ibp-traj-launch-template-from-failed-ami-poll up to and including step task#7 (the trajectory first polls an AMI that does not become available, then issues CreateLaunchTemplate with a LaunchTemplateName and a LaunchTemplateData block).
3. Observe the emulator answers HTTP 400 with no CreateLaunchTemplateResponse, where the recording has HTTP 200 and a launchTemplate with defaultVersionNumber '1' and latestVersionNumber '1'.
4. Confirm the follow-on effect: the template does not exist, so any later DescribeLaunchTemplates / RunInstances-by-template in the trajectory has nothing to resolve.
5. Re-run replay_wire_corpus after the fix and confirm this step passes.
