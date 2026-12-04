Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-agentcore-control__cloudformation.deploy-configuration-bundle-round-trip-then-stack-delete
Issue-Key: bedrock-agentcore-control__cloudformation.deploy-configuration-bundle-round-trip-then-stack-delete|run#18|AssertionError|assert bundle["components"] == want_components, f"components {bundle['components']!r}"
Issue-Commit: 3444826ae1923ec88eec228efb5f508e214a9ebc

# bedrock-agentcore-control + cloudformation: AWS::BedrockAgentCore::ConfigurationBundle stores component configuration document values with native JSON types instead of CloudFormation's stringified scalars

> _Note: this issue was identified against the code base at commit `3444826ae1923ec88eec228efb5f508e214a9ebc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
One net-new root cause, grounded in the single failing check listed under '### bedrock-agentcore-control__cloudformation' that no open issue owns. The other ten failures under that heading are already filed (20261202T054241Z-bedrock-agentcore-control-cloudformation-7-net-new-causes.md, 20261203T135902Z-bedrock-agentcore-control-cloudformation-ref-of-aws-bedrockagentcore.md, and the stub-blocked ListEvaluators issue) and none of them describes the component round-trip below; no open issue mentions ConfigurationBundle at all.

Cause 1 of 1: a ConfigurationBundle created through CloudFormation reads back through bedrock-agentcore-control with the template's scalar component-configuration values still typed as JSON booleans/numbers, where CloudFormation hands the resource provider the stringified scalars.
AWS: Smithy (bedrock-agentcore-control) GetConfigurationBundle output member `components` is @required, target ComponentConfigurationMap = map<ComponentIdentifier, ComponentConfiguration>, and ComponentConfiguration.configuration is a @required @document member ("The configuration values as a flexible JSON document"). The model therefore does not constrain the scalar types; the requirement is recorded behavior only. The recording shows that a CloudFormation resource of type AWS::BedrockAgentCore::ConfigurationBundle whose Properties.Components declares, for one component identifier, Configuration with a boolean member and an integer member reaches CREATE_COMPLETE and that GetConfigurationBundle then reports that component's `configuration` document with each templated scalar as its string form — the general rule being CloudFormation's own property coercion: a scalar inside a template property is passed to the resource provider as its string representation (`true` for the boolean, the decimal digits for the number), while the member names and the document's nesting are unchanged.
Emulator: for the same stack, every identity output already agrees (Ref == bundleArn, GetAtt BundleId == bundleId, GetAtt BundleArn/VersionId == GetConfigurationBundle's bundleArn/versionId, bundleName matches), but GetConfigurationBundle returns the component's `configuration` with the raw JSON types taken verbatim from the template body — a JSON `true` and a JSON number instead of the strings — so the document a client reads back is not the document AWS stores.
Why: a client that deploys a bundle by template and then reads it back through GetConfigurationBundle (or diffs the read-back document against what it templated, or feeds it to a consumer that parses the documented string form) sees a different JSON type for every scalar than AWS produces: `configuration["enabled"]` is a bool rather than the string "true", so string comparisons, `==`-based drift detection and any typed deserializer built on AWS's shape all fail or mis-read, even though the stack reported success.
Fix: the AWS::BedrockAgentCore::ConfigurationBundle resource provider in the CloudFormation service's resource registry — its property mapping for Components[*].Configuration must apply CloudFormation's scalar-to-string coercion before calling CreateConfigurationBundle, so the stored document carries the stringified scalars (the same values GetConfigurationBundle/ListConfigurationBundleVersions echo). If instead the coercion is correct and the bedrock-agentcore-control state is re-typing the document, the defect is in the CreateConfigurationBundle handler's document storage/serialization in the bedrock-agentcore-control service.
Traces: bedrock-agentcore-control__cloudformation.deploy-configuration-bundle-round-trip-then-stack-delete.

## Evidence
Check bedrock-agentcore-control__cloudformation.deploy-configuration-bundle-round-trip-then-stack-delete, mismatch at the components assertion (line 221 of the check):

  AssertionError: components {'sim2real_component': {'configuration': {'enabled': True, 'threshold': 7}}}

Expected (AWS, recorded): {'<component-id>': {'configuration': {'enabled': 'true', 'threshold': '7'}}} — i.e. the same component identifier and the same document member names, with each templated scalar in its string form. Actual (emulator): the same map with the scalars as a JSON boolean and a JSON number. The component identifier, member names and the numeric/boolean values shown are the templated values of one run and only fill the template; the requirement is that every scalar in Components[*].Configuration reads back as its stringified form.

Everything the check asserted before this point passed on the emulator (stack CREATE_COMPLETE; Ref == ListConfigurationBundles bundleArn; GetAtt BundleId == bundleId; GetAtt BundleArn/VersionId == GetConfigurationBundle bundleArn/versionId; bundleName). The assertions after it (ListTagsForResource on the bundle ARN returning both the stack-propagated and the templated tag, and GetConfigurationBundle answering ResourceNotFoundException / "Configuration bundle not found" after the stack delete) were never reached and are unverified.

## Steps to Reproduce
1. Boot the emulator and replay the behavioral suite; the failure is bedrock-agentcore-control__cloudformation.deploy-configuration-bundle-round-trip-then-stack-delete.
2. CreateStack with a single resource of type AWS::BedrockAgentCore::ConfigurationBundle whose Properties are BundleName (alphanumeric/underscore name), Tags [{Key,Value}], and Components = { "<component_id>": { "Configuration": { "enabled": true, "threshold": 7 } } }, plus Outputs BundleRef = {"Ref": "Bundle"}, BundleId = {"Fn::GetAtt": ["Bundle","BundleId"]}, BundleArn = GetAtt Bundle.BundleArn, VersionId = GetAtt Bundle.VersionId.
3. Wait for CREATE_COMPLETE and read DescribeStacks outputs.
4. Call bedrock-agentcore-control GetConfigurationBundle(bundleId=<the BundleId output>) and inspect components["<component_id>"]["configuration"]: AWS reports {"enabled": "true", "threshold": "7"}; the emulator reports {"enabled": true, "threshold": 7}.
5. (Still unverified behind this failure) ListTagsForResource(resourceArn=<bundleArn>) should return both the propagated stack tag and the templated bundle tag, and after DeleteStack, GetConfigurationBundle(bundleId=...) should fail with ResourceNotFoundException / "Configuration bundle not found".
