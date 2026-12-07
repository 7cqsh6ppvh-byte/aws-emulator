Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appconfig__cloudformation.deploy-cfn-appconfig-extension-name-with-slash-rejected
Issue-Key: appconfig__cloudformation|GetExtension|ResourceNotFoundException
Issue-Commit: 6eab13c878ae60707112cb1f8a580b0e9909c0da

# appconfig__cloudformation: an AWS::AppConfig::Extension in a CREATE_COMPLETE stack does not exist in AppConfig — GetExtension on the stack's Ref output answers ResourceNotFoundException

> _Note: this issue was identified against the code base at commit `6eab13c878ae60707112cb1f8a580b0e9909c0da`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetExtension

## Description
One cause.

Cause 1 of 1: a CloudFormation stack whose only resource is a valid AWS::AppConfig::Extension reaches CREATE_COMPLETE and publishes an extension identifier in its Outputs (Ref of the AWS::AppConfig::Extension logical resource), but AppConfig does not hold that extension: GetExtension on the published identifier is refused 404 ResourceNotFoundException while the stack still owns the resource. Failing check id: appconfig__cloudformation.deploy-cfn-appconfig-extension-name-with-slash-rejected.

AWS: Smithy (appconfig): CreateExtension POST /extensions, input Name @pattern ^[^\/#:\n]{1,64}$ (required) and Actions (required), output Extension{Id @pattern ^[a-z0-9]{4,7}$, Name, VersionNumber, Arn, Description, Actions, Parameters} with HTTP 201; GetExtension GET /extensions/{ExtensionIdentifier} returns that same Extension shape with 200 and models ResourceNotFoundException (client, httpError 404). Recorded behavior: a stack that declares AWS::AppConfig::Extension drives CreateExtension, so Ref on the resource yields an identifier GetExtension resolves — the extension is readable for as long as the stack owns it, with Name equal to the template's Name. ResourceNotFoundException with the message `Extension could not be found for account <accountId>.` (fixed text plus the caller's account id as the only variable part) is AWS's answer only AFTER the owning stack has been deleted; the same check asserts exactly that message on the post-delete read, so the wording itself is not in question here — the timing is.

Emulator: immediately after the stack reports CREATE_COMPLETE, `appconfig GetExtension(ExtensionIdentifier=<stack output value>)` raises `ResourceNotFoundException: An error occurred (ResourceNotFoundException) when calling the GetExtension operation: Extension could not be found for account <accountId>.` — i.e. the 404 that should only follow deletion is served while the resource is live. The resource handler therefore reports a successful create (and mints a physical id / Ref value) without the extension existing in AppConfig state, or mints a Ref value that is not a usable ExtensionIdentifier. The positive control of the check dies here, so the check never gets to exercise the '/'-in-Name rejection it exists for.

Why: a client that deploys an extension through CloudFormation and then configures it — GetExtension/UpdateExtension, or an AWS::AppConfig::ExtensionAssociation or a CreateExtensionAssociation pointing at the published id — cannot find the resource the stack claims to own. Worse, the post-delete not-found assertion can no longer be distinguished from the pre-delete read, so deletion appears to be a no-op from the client's point of view.

Fix: the AWS::AppConfig::Extension resource handler's Create path in the CloudFormation resource-provider layer (it must call appconfig CreateExtension and record the returned Id as the resource's physical id / Ref value), and/or the stack's Ref resolution for that resource type so the published value is a valid ExtensionIdentifier.

Related open issue: 20261117T184012Z-appconfig-cloudformation-3-net-new-causes-in-cloudformation-s-appconfig.md describes the same symptom under its Cause 2, but the replay report does not report this check as owned by it, so it is filed here rather than dropped.

Traces: appconfig__cloudformation.deploy-cfn-appconfig-extension-name-with-slash-rejected (positive control, before the negative '/'-in-Name case is reached).

## Evidence
Replay of appconfig__cloudformation.deploy-cfn-appconfig-extension-name-with-slash-rejected, verdict [error]:

  File "client.py", line 1094, in _make_api_call
    raise error_class(parsed_response, operation_name)
  botocore.errorfactory.ResourceNotFoundException: An error occurred (ResourceNotFoundException) when calling the GetExtension operation: Extension could not be found for account 000000000000.

The raising call is the positive control, immediately after the stack reached CREATE_COMPLETE:

  status = _poll_terminal(cf, ok_stack_id)                      # CREATE_COMPLETE
  ok_ext_id = cf.describe_stacks(StackName=ok_stack_id)["Stacks"][0]["Outputs"][0]["OutputValue"]
  ok_ext = appconfig.get_extension(ExtensionIdentifier=ok_ext_id)   # <-- 404 here
  assert ok_ext["Name"] == ok_name

Expected: HTTP 200 with the Extension shape, Name equal to the template's Name.
Actual: HTTP 404 ResourceNotFoundException, message `Extension could not be found for account <accountId>.` — fixed text `Extension could not be found for account ` + the caller's account id + `.`; the account id (`000000000000` in this run) is the only variable part and is environment-specific. That message is correct only for the post-delete read later in the same check; here the resource is still owned by a CREATE_COMPLETE stack.

## Steps to Reproduce
1. Replay the behavioral suite against the emulator.
2. Re-run check appconfig__cloudformation.deploy-cfn-appconfig-extension-name-with-slash-rejected.
3. Equivalently, by hand: create a stack whose single resource is AWS::AppConfig::Extension with a slash-free Name and one ON_DEPLOYMENT_START action (Uri = the default event bus ARN), and an Output of {"Ref": "Ext"}; wait for CREATE_COMPLETE; read the output value; call appconfig GetExtension(ExtensionIdentifier=<that value>). It is refused 404 ResourceNotFoundException instead of returning the extension.
