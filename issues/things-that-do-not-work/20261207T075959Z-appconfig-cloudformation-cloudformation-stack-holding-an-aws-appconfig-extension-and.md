Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appconfig__cloudformation.deploy-cfn-appconfig-extension-association-tag-updates-round-trip
Issue-Key: appconfig__cloudformation.deploy-cfn-appconfig-extension-association-tag-updates-round-trip|run#12|AssertionError|assert status == "CREATE_COMPLETE", f"expected CREATE_COMPLETE, got {status!r}"
Issue-Commit: 55b49505570b3fbb1cfe97d232a757931f3e292e

# CloudFormation stack holding an AWS::AppConfig::Extension and ExtensionAssociation never creates: it ends ROLLBACK_COMPLETE instead of CREATE_COMPLETE

> _Note: this issue was identified against the code base at commit `55b49505570b3fbb1cfe97d232a757931f3e292e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
One net-new cause, reached through a CloudFormation stack that declares AppConfig extension resources.

Cause 1 of 1: a CreateStack whose template declares an AWS::AppConfig::Application, an AWS::AppConfig::Extension (one ON_DEPLOYMENT_START action whose Uri is an EventBridge default-bus ARN built with Fn::Sub) and an AWS::AppConfig::ExtensionAssociation binding that extension to the application — all three carrying a Tags property — never reaches a successful create: CloudFormation rolls the whole stack back.

AWS: a template whose resource properties are all valid creates each resource and the stack settles in CREATE_COMPLETE, after which DescribeStacks reports that status and resolves every Ref/GetAtt output. The resources in this template are modelled and valid: Smithy (appconfig) CreateExtension takes required Name (pattern ^[^\/#:\n]{1,64}$), required Actions (ActionsMap, 1-5 entries) and optional Tags (TagMap, 0-50) and answers 201 with Id/Arn/VersionNumber; CreateExtensionAssociation takes required ExtensionIdentifier and ResourceIdentifier (Identifier, 1-2048) plus optional Tags and answers 201 with Id/Arn/ExtensionArn/ResourceArn. Both model BadRequestException (400) / ResourceNotFoundException (404) only for input that is actually invalid or absent, and nothing here is. The extension name and the application ARN passed as ResourceIdentifier satisfy those constraints, so no modelled error applies and CREATE_COMPLETE is the only correct terminal status.

Emulator: DescribeStacks polling for a terminal status returns 'ROLLBACK_COMPLETE' — the create of at least one of the AppConfig resources is reported as failed, so CloudFormation rolls back and the check dies at the very first assertion (`expected CREATE_COMPLETE, got 'ROLLBACK_COMPLETE'`) before any output, identity or tag assertion runs. Hypothesis: the AWS::AppConfig::Extension / ::ExtensionAssociation resource providers fail their Create — plausibly the association's Create cannot resolve the extension the sibling Extension resource claims to have created (see the open issue 20261117T184012Z-appconfig-cloudformation-3-net-new-causes-in-cloudformation-s-appconfig.md, whose Cause 2 records that a stack-created Extension does not exist in AppConfig), or the Tags property on these two resource types is rejected.

Note this is NOT the failure that open issue carries for this check: its replay key for this check is `_outputs#13|KeyError|return {o["OutputKey"]: o["OutputValue"] ...}`, i.e. a create that SUCCEEDED and then served Outputs without OutputValue. The stack now never creates at all, which is a strictly earlier and distinct defect and is not covered by that issue.

Why: a client cannot deploy AppConfig extensions or extension associations through CloudFormation at all. The stack is rolled back, so every resource in it is discarded; infrastructure-as-code pipelines that bundle an extension with the application it decorates fail outright rather than converging, and the client gets no diagnosable per-resource reason — only a rolled-back stack.

Fix: the CloudFormation AWS::AppConfig::Extension and AWS::AppConfig::ExtensionAssociation resource providers' Create path (they must call appconfig CreateExtension / CreateExtensionAssociation, persist the returned Id and Arn for Ref/GetAtt, and accept the Tags property) and the stack-create rollback path that currently swallows the per-resource failure.

Traces: appconfig__cloudformation.deploy-cfn-appconfig-extension-association-tag-updates-round-trip

## Evidence
Expected: DescribeStacks on the created stack settles at StackStatus 'CREATE_COMPLETE', then Outputs resolve AppId/ExtId/ExtArn/AssocId/AssocArn/AssocExtensionArn/AssocResourceArn and appconfig GetExtension / GetExtensionAssociation / ListTagsForResource agree with them.

Actual: the poll's first terminal status is 'ROLLBACK_COMPLETE'.

Replay output:
  File "check_appconfig__cloudformation_deploy_cfn_appconfig_extension_association_tag_updates_round_trip.py", line 143, in run
    assert status == "CREATE_COMPLETE", f"expected CREATE_COMPLETE, got {status!r}"
  AssertionError: expected CREATE_COMPLETE, got 'ROLLBACK_COMPLETE'

The asserted value is the literal status token 'CREATE_COMPLETE' (fixed text from the CloudFormation StackStatus enum); the stack name, application name and extension name in the template are per-run generated values and are not part of the requirement.

## Steps to Reproduce
Replay the behavioral suite and re-run exactly this check:
1. appconfig__cloudformation.deploy-cfn-appconfig-extension-association-tag-updates-round-trip

Equivalently, by hand: CreateStack with a template holding (a) AWS::AppConfig::Application with Name and Tags, (b) AWS::AppConfig::Extension with Name, Actions.ON_DEPLOYMENT_START = [{Name, Uri: arn:${AWS::Partition}:events:${AWS::Region}:${AWS::AccountId}:event-bus/default}] and Tags, (c) AWS::AppConfig::ExtensionAssociation with ExtensionIdentifier {Ref: Ext}, ResourceIdentifier the application ARN via Fn::Sub, and Tags; plus Outputs for Ref/GetAtt of each. Poll DescribeStacks until terminal: it reports ROLLBACK_COMPLETE instead of CREATE_COMPLETE.
