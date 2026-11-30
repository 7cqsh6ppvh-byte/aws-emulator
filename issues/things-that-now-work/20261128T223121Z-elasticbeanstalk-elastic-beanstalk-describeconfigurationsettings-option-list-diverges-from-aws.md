Issue-Source: trace-sweep-divergence
Issue-Trace: elasticbeanstalk-configuration-template-lifecycle-and-validation
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elasticbeanstalk-configuration-template-lifecycle-and-validation elasticbeanstalk-environment-create-option-setting-reflected
Issue-Shape-Id: com.amazonaws.elasticbeanstalk#AWSElasticBeanstalkService
Issue-Key: elasticbeanstalk|DescribeConfigurationSettings|2xx->2xx|$.DescribeConfigurationSettingsResponse.DescribeConfigurationSettingsResult.ConfigurationSettings.member.OptionSettingDetails.member[*]
Issue-Key: elasticbeanstalk|DescribeConfigurationSettings|2xx->2xx|$.DescribeConfigurationSettingsResponse.DescribeConfigurationSettingsResult.ConfigurationSettings.member.OptionSettings.member[*]
Issue-Key: elasticbeanstalk|DescribeConfigurationSettings|2xx->2xx|$.DescribeConfigurationSettingsResponse.DescribeConfigurationSettingsResult.ConfigurationSettings.member.OptionSettings.member[*].Value
Issue-Key: elasticbeanstalk|DescribeConfigurationSettings|2xx->2xx|$.DescribeConfigurationSettingsResponse.DescribeConfigurationSettingsResult.ConfigurationSettings.member.OptionSettingDetails.member[*].Namespace
Issue-Key: elasticbeanstalk|DescribeConfigurationSettings|2xx->2xx|$.DescribeConfigurationSettingsResponse.DescribeConfigurationSettingsResult.ConfigurationSettings.member.OptionSettingDetails.member[*].OptionName
Issue-Key: elasticbeanstalk|DescribeConfigurationSettings|2xx->2xx|$.DescribeConfigurationSettingsResponse.DescribeConfigurationSettingsResult.ConfigurationSettings.member.OptionSettingDetails.member[*].OptionSource
Issue-Key: elasticbeanstalk|DescribeConfigurationSettings|2xx->2xx|$.DescribeConfigurationSettingsResponse.DescribeConfigurationSettingsResult.ConfigurationSettings.member.OptionSettingDetails.member[*].OptionSource.Identifier
Issue-Key: elasticbeanstalk|DescribeConfigurationSettings|2xx->2xx|$.DescribeConfigurationSettingsResponse.DescribeConfigurationSettingsResult.ConfigurationSettings.member.OptionSettingDetails.member[*].OptionSource.Origin
Issue-Key: elasticbeanstalk|DescribeConfigurationSettings|2xx->2xx|$.DescribeConfigurationSettingsResponse.DescribeConfigurationSettingsResult.ConfigurationSettings.member.OptionSettingDetails.member[*].ResourceName
Issue-Key: elasticbeanstalk|DescribeConfigurationSettings|2xx->2xx|$.DescribeConfigurationSettingsResponse.DescribeConfigurationSettingsResult.ConfigurationSettings.member.OptionSettings.member[*].Namespace
Issue-Key: elasticbeanstalk|DescribeConfigurationSettings|2xx->2xx|$.DescribeConfigurationSettingsResponse.DescribeConfigurationSettingsResult.ConfigurationSettings.member.OptionSettings.member[*].OptionName
Issue-Key: elasticbeanstalk|DescribeConfigurationSettings|2xx->2xx|$.DescribeConfigurationSettingsResponse.DescribeConfigurationSettingsResult.ConfigurationSettings.member.OptionSettings.member[*].ResourceName
Issue-Commit: 40a18db47a25beb156e41a3a88717412175f8ec1

# Elastic Beanstalk DescribeConfigurationSettings option list diverges from AWS: wrong namespace membership and ordering, OptionSource emitted as an empty string, API-set options not reflected

> _Note: this issue was identified against the code base at commit `40a18db47a25beb156e41a3a88717412175f8ec1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeConfigurationSettings

## Description
This issue bundles 2 net-new causes, both in the elasticbeanstalk DescribeConfigurationSettings read model. They share one root fault: the emulator synthesizes the per-configuration option list from a fixed internal option catalog instead of from the configuration set's own resolved settings, so the list's membership and ordering do not match AWS and the per-entry provenance (OptionSource) is not modeled.

Cause 1 of 2: DescribeConfigurationSettings omits the aws:cloudformation:template:parameter options from a configuration template's settings and emits OptionSource as an empty string. Fixture elasticbeanstalk-configuration-template-lifecycle-and-validation, steps task#6 and task#9.
AWS: Smithy: DescribeConfigurationSettings (input ApplicationName required, TemplateName / EnvironmentName; output ConfigurationSettings -> ConfigurationSettingsDescriptionList); ConfigurationSettingsDescription.OptionSettings -> ConfigurationOptionSettingsList of ConfigurationOptionSetting {ResourceName, Namespace, OptionName, Value}. The wire response additionally carries ConfigurationSettings.member.OptionSettingDetails, whose entries add an OptionSource structure {Identifier, Origin} — that member is not in the Smithy model, so for OptionSettingDetails and OptionSource this is recorded behavior only. The recording shows AWS returning, for a configuration template built from a solution stack, a settings list that INCLUDES the service-supplied aws:cloudformation:template:parameter namespace options (EnvironmentVariables, AppSource, HooksPkgUrl, InstancePort, ...), each with OptionSource {Identifier: 'Service', Origin: 'Service'}, interleaved with the aws:autoscaling:*, aws:ec2:vpc and aws:elasticbeanstalk:* options in AWS's own ordering, and every entry carrying an OptionSource STRUCTURE.
Emulator: at the positions where AWS returns the aws:cloudformation:template:parameter entries the emulator returns entirely different options — e.g. at OptionSettingDetails.member[7] AWS returns Namespace 'aws:cloudformation:template:parameter' / OptionName 'EnvironmentVariables' and the emulator returns Namespace 'aws:autoscaling:asg' / OptionName 'Cooldown'; at member[9] AWS returns .../AppSource and the emulator returns 'aws:autoscaling:asg'/'MaxSize'; at member[11] AWS returns .../HooksPkgUrl and the emulator returns 'aws:autoscaling:launchconfiguration'/'BlockDeviceMappings' with OptionSource serialized as the empty string '' instead of the {Identifier, Origin} structure; at member[13] AWS returns .../InstancePort and the emulator returns 'aws:autoscaling:launchconfiguration'/'DisableIMDSv1'. The divergence runs the length of both OptionSettings and OptionSettingDetails (100+ diverging indices in the cluster key), i.e. the whole list is shifted and its membership is wrong, not one entry.
Why: a client that reads a template's settings by indexing or by scanning for a namespace (the AWS CLI 'describe-configuration-settings', CloudFormation's AWS::ElasticBeanstalk::ConfigurationTemplate drift read, and any tool that resolves an option's effective value) sees options AWS never reports at those positions and cannot find the aws:cloudformation:template:parameter options at all; code that reads OptionSource.Origin to distinguish service defaults from user/API overrides type-errors on a string where a structure is modeled.
Fix: the DescribeConfigurationSettings handler and the state it reads — the configuration-settings projection must enumerate the configuration set's own resolved option settings (including the service-supplied aws:cloudformation:template:parameter namespace) in AWS's order, and the serializer must always emit OptionSource as a structure with Identifier and Origin, never as an empty scalar.
Traces: elasticbeanstalk-configuration-template-lifecycle-and-validation#task#6 (representative), elasticbeanstalk-configuration-template-lifecycle-and-validation#task#9.

Cause 2 of 2: an option supplied in CreateEnvironment's OptionSettings is not reflected back by DescribeConfigurationSettings, and its OptionSource is emitted as an empty string instead of {Identifier: 'API', Origin: 'API'}. Fixture elasticbeanstalk-environment-create-option-setting-reflected, step task#5.
AWS: Smithy: DescribeConfigurationSettings output ConfigurationSettings -> ConfigurationSettingsDescription.OptionSettings -> ConfigurationOptionSetting {ResourceName, Namespace, OptionName, Value}; OptionSettingDetails/OptionSource are recorded behavior only. The recording shows that after an environment is created with an explicit option setting, AWS returns that option in the environment's configuration settings, in the namespace it was set in, and marks its provenance as API-sourced: OptionSettingDetails.member[1] = Namespace 'aws:elasticbeanstalk:application:environment', OptionName 'SPRING_PROFILES_ACTIVE', OptionSource {Identifier: 'API', Origin: 'API'}; the following entry is the platform container option (Namespace 'aws:elasticbeanstalk:container:python', OptionName 'NumThreads') with OptionSource {Identifier: 'Service', Origin: 'Service'}.
Emulator: the API-set option is absent and the list is the internal catalog instead: member[1].Namespace is 'aws:cloudformation:template:parameter' (expected 'aws:elasticbeanstalk:application:environment'), member[1].OptionName is 'StaticFiles' (expected 'SPRING_PROFILES_ACTIVE'), and member[1].OptionSource is the empty string '' where a {Identifier, Origin} structure is expected (type_mismatch); the same shift continues at member[2] ('aws:cloudformation:template:parameter'/'EnvironmentVariables' instead of 'aws:elasticbeanstalk:container:python'/'NumThreads', OptionSource ''), member[3] ('AppSource' instead of 'StaticFiles') and member[4] onward. Status is 200 on both sides; only the body diverges.
Why: the round trip a client relies on is broken — an application that sets an environment variable or a container option at CreateEnvironment (or UpdateEnvironment) and then reads it back to confirm it took effect never sees it, so it either retries forever or concludes the option was rejected; and because provenance is unmodeled, a client cannot tell its own API-set overrides from service defaults, which is how tooling decides what to re-send on an update.
Fix: CreateEnvironment/UpdateEnvironment option handling must persist the supplied OptionSettings into the environment's configuration state tagged with API provenance, and the DescribeConfigurationSettings handler must merge that persisted set over the platform defaults rather than returning the static catalog; the serializer must emit OptionSource as the {Identifier, Origin} structure.
Traces: elasticbeanstalk-environment-create-option-setting-reflected#task#5.

No open issue owns either replay key (the replay reports owned_by: [] for both clusters). The nearest open issues are 20261124T160907Z-cloudformation-elasticbeanstalk-elastic-beanstalk-option-catalog-omits-aws-autoscaling-launchconfiguration.md (a single missing option in the catalog) and 20261121T141417Z-elasticbeanstalk-elastic-beanstalk-control-plane-records-diverge-no-deployment.md; neither covers the list membership/ordering, the OptionSource serialization, or the API-set-option round trip reported here.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up: true, score 93.0%, 10 mismatched steps).

Cause 1 — fixture elasticbeanstalk-configuration-template-lifecycle-and-validation, step task#6 (cluster also covers task#9), operation DescribeConfigurationSettings, verdict mismatch, expected_status 200, actual_status 200:
  $...ConfigurationSettings.member.OptionSettingDetails.member[7]: missing — expected {'Namespace': 'aws:cloudformation:template:parameter', 'OptionName': 'EnvironmentVariables', 'OptionSource': {'Identifier': 'Service', 'Origin': 'Service'}}, got {'Namespace': 'aws:autoscaling:asg', 'OptionName': 'Cooldown', 'OptionSource': {'Identifier': 'Service', 'Origin': 'Service'}}
  member[9]: expected {'Namespace': 'aws:cloudformation:template:parameter', 'OptionName': 'AppSource', ...}, got {'Namespace': 'aws:autoscaling:asg', 'OptionName': 'MaxSize', ...}
  member[11]: expected {'Namespace': 'aws:cloudformation:template:parameter', 'OptionName': 'HooksPkgUrl', 'OptionSource': {'Identifier': 'Service', 'Origin': 'Service'}}, got {'Namespace': 'aws:autoscaling:launchconfiguration', 'OptionName': 'BlockDeviceMappings', 'OptionSource': ''}
  member[13]: expected {'Namespace': 'aws:cloudformation:template:parameter', 'OptionName': 'InstancePort', ...}, got {'Namespace': 'aws:autoscaling:launchconfiguration', 'OptionName': 'DisableIMDSv1', ...}
  The cluster's divergence key lists 100+ diverging indices across both OptionSettings and OptionSettingDetails.

Cause 2 — fixture elasticbeanstalk-environment-create-option-setting-reflected, step task#5, operation DescribeConfigurationSettings, verdict mismatch, expected_status 200, actual_status 200:
  $...OptionSettingDetails.member[1].OptionSource: type_mismatch — expected {'Identifier': 'API', 'Origin': 'API'}, got ''
  $...OptionSettingDetails.member[1].Namespace: value_mismatch — expected 'aws:elasticbeanstalk:application:environment', got 'aws:cloudformation:template:parameter'
  $...OptionSettingDetails.member[1].OptionName: value_mismatch — expected 'SPRING_PROFILES_ACTIVE', got 'StaticFiles'
  $...OptionSettingDetails.member[2].OptionSource: type_mismatch — expected {'Identifier': 'Service', 'Origin': 'Service'}, got ''
  $...OptionSettingDetails.member[2].Namespace: value_mismatch — expected 'aws:elasticbeanstalk:container:python', got 'aws:cloudformation:template:parameter'
  $...OptionSettingDetails.member[2].OptionName: value_mismatch — expected 'NumThreads', got 'EnvironmentVariables'
  $...OptionSettingDetails.member[3].OptionName: value_mismatch — expected 'StaticFiles', got 'AppSource'
  $...OptionSettingDetails.member[4].OptionSource: type_mismatch — expected {'Identifier': 'Service', 'Origin': 'Service'}, got ''

Model evidence (services/service-com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice/smithy-model/com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice.json): DescribeConfigurationSettings output ConfigurationSettings -> ConfigurationSettingsDescriptionList; ConfigurationSettingsDescription.OptionSettings -> ConfigurationOptionSettingsList of ConfigurationOptionSetting {ResourceName, Namespace, OptionName, Value}. OptionSettingDetails and OptionSource are not modeled (recorded behavior only).

## Steps to Reproduce
1. git clone the repo and boot the emulator built from this checkout.
2. Replay the wire fixture corpus (trace set simparity-wire-aws-v1).
3. Cause 1: replay fixture elasticbeanstalk-configuration-template-lifecycle-and-validation and stop at step task#6 (CreateApplication -> CreateConfigurationTemplate from a solution stack -> DescribeConfigurationSettings with ApplicationName + TemplateName). Compare the returned ConfigurationSettings.member.OptionSettingDetails list element-by-element with the recorded response: entries 7, 9, 11, 13 ... carry different Namespace/OptionName than AWS, the aws:cloudformation:template:parameter options are absent, and some entries serialize OptionSource as ''. Step task#9 of the same fixture shows the identical divergence.
4. Cause 2: replay fixture elasticbeanstalk-environment-create-option-setting-reflected and stop at step task#5 (CreateApplication -> CreateApplicationVersion -> CreateEnvironment with an explicit OptionSettings entry Namespace 'aws:elasticbeanstalk:application:environment' / OptionName 'SPRING_PROFILES_ACTIVE' -> DescribeConfigurationSettings for that environment). The API-set option is not present in OptionSettingDetails; member[1] is a catalog entry ('aws:cloudformation:template:parameter'/'StaticFiles') and its OptionSource is '' instead of {'Identifier': 'API', 'Origin': 'API'}.
5. Both steps return HTTP 200; the divergence is entirely in the response body.

## Resolution

Both causes are fixed as ONE rule: every parameter of the environment STACK a
platform version builds is part of each configuration set for that version, and
a read attributes every option of the set to the layer it is OWED to — the API
where the configuration set itself holds the setting, the SERVICE where the
platform version put it there (a parameter the service derives and fills for the
stack it builds, or an option its catalog defines a default for), and NO layer
at all, the empty element, where nothing has filled it: an option the version
defines without defaulting, or a parameter whose content the CONFIGURATION
provides while the configuration provides none (the proxy's static-file
mappings).

The layer was previously derived from whether a VALUE was in force, so the four
stack parameters this emulator derives no value for were reported owed to no
layer where the recording attributes them to the service; and the stack's
parameter list was missing the port the instances serve on, so that parameter
was absent from every set. The attribution now follows WHO FILLS the parameter,
the port is in the set at the documented default instance port, and the three
reads of a configuration set (a template, an environment's deployed
configuration, its draft) share the one projection, so they cannot report it
three ways.

Two claims in the report above are the positional reading of a list diff rather
than emulator behaviour, and are left standing here so they are not re-filed:
the `aws:cloudformation:template:parameter` options are NOT absent from a
template's settings, and an option supplied at `CreateEnvironment` IS reported
back with `OptionSource {API, API}` (both are asserted over the wire by
`tests/all/configuration_resolution.rs` and
`tests/all/effective_configuration_option_set.rs`). The report's "never as an
empty scalar" is contradicted by the same corpus, which records `''` for the
static-file mappings parameter: the ELEMENT is always there, its members are not.

What the replay still reports, left here so the gap is not lost: the recorded
answer's exact membership and order is still not reached. What remains is the
CONTENT of the per-platform-version option catalog AWS publishes — a handful of
options that version defines which this catalog does not (one of them,
`aws:autoscaling:launchconfiguration` / `DisableDefaultEC2SecurityGroup`, is
owned by its own open issue) — and the service's own ORDER for the list, which
is internal to AWS: the recorded sequence interleaves namespaces (a template
parameter at index 2, a platform property at 5, more parameters at 7, 9, 11, 13),
so it is neither alphabetical nor grouped, and no rule this emulator can state
produces it. Neither is a rule of the composition or of the attribution.
