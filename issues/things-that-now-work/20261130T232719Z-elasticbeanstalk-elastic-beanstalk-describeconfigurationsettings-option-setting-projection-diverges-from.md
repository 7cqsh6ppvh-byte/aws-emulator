Issue-Source: trace-sweep-divergence
Issue-Trace: elasticbeanstalk-configuration-template-lifecycle-and-validation
Issue-Step: task#6
Issue-Severity: MEDIUM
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
Issue-Commit: c2a60fd87bb87043874ef5a6d9d298a695072a53

# Elastic Beanstalk DescribeConfigurationSettings option-setting projection diverges from AWS

> _Note: this issue was identified against the code base at commit `c2a60fd87bb87043874ef5a6d9d298a695072a53`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeConfigurationSettings

## Description
2 causes. DescribeConfigurationSettings answers 200 in both cases, but the ConfigurationSettings.OptionSettings / OptionSettingDetails list it projects is not the list AWS projects: its membership and order differ, the per-option ResourceName is dropped, and the OptionSource that records WHERE an option's value came from is wrong. The two causes are the same projection fault reached from the two sources DescribeConfigurationSettings can be asked about (a saved configuration template and a running environment), so they are filed together; a fixer must close BOTH before submitting.

Cause 1 of 2 — saved configuration template: the option list for a template is neither ordered nor attributed as AWS orders and attributes it.
AWS: Smithy: DescribeConfigurationSettings(ApplicationName required, TemplateName | EnvironmentName) -> ConfigurationSettingsDescriptions.ConfigurationSettings: list<ConfigurationSettingsDescription>, whose OptionSettings is list<ConfigurationOptionSetting{ResourceName (@length 1..256), Namespace, OptionName, Value}>. The OptionSettingDetails member and its OptionSource{Origin,Identifier} are not in the Smithy model — recorded behavior only. The recording shows AWS returning, in one contiguous list, entries across many namespaces (aws:ec2:vpc, aws:autoscaling:trigger, aws:autoscaling:asg, aws:autoscaling:launchconfiguration, ...), each resource-bound option carrying its ResourceName (e.g. the VPC option carries ResourceName=AWSEBSecurityGroup, the scale-down trigger option carries ResourceName=AWSEBAutoScalingScaleDownPolicy, the ASG options carry ResourceName=AWSEBAutoScalingGroup), and each entry carrying an OptionSource that is either absent/empty (no value materialised), {Origin: Service, Identifier: Service} for a platform default, or {Origin: SavedConfig, Identifier: <the template name from the request>} for a value the saved configuration itself supplies. The template name in that Identifier is a value taken from the request, not fixed text.
Emulator: at the same list positions it emits a different, shorter and differently ordered catalog — a run of aws:autoscaling:launchconfiguration options (DisableIMDSv1, EC2KeyName, IamInstanceProfile, ImageId, ...) where AWS has the aws:ec2:vpc / aws:autoscaling:trigger / aws:autoscaling:asg entries; it emits NO ResourceName on resource-bound options; and it never uses Origin=SavedConfig for a value the template supplies, reporting {Origin: Service, Identifier: Service} or an empty OptionSource instead. Over 150 element paths under ConfigurationSettings.member.OptionSettingDetails.member[...] and ConfigurationSettings.member.OptionSettings.member[...] diverge (missing entries, value_mismatch on Namespace/OptionName/ResourceName/Value, type_mismatch on OptionSource).
Why: a client reading back a saved configuration cannot tell which settings the template actually pins (Origin=SavedConfig) from the platform defaults, and cannot address a resource-scoped option at all because ResourceName is absent — so tooling that round-trips a template (describe, edit, UpdateConfigurationTemplate / CreateEnvironment --template-name) silently drops the resource binding and the saved overrides.
Fix: the DescribeConfigurationSettings handler's option-settings projection for a configuration template, plus the stored template state it reads: build the full namespace-ordered option set, carry ResourceName through for resource-bound options, and attribute each entry's OptionSource from where the value came from (SavedConfig with the template name, Service for a platform default, empty when unset).
Traces: elasticbeanstalk-configuration-template-lifecycle-and-validation#task#6 and #task#9.

Cause 2 of 2 — running environment, API-supplied option settings not reflected: options passed to CreateEnvironment do not come back, and are not attributed to the API.
AWS: recorded behavior only for OptionSource (not modeled); ConfigurationOptionSetting{Namespace, OptionName, Value, ResourceName} is Smithy-modeled as above. The recording shows that when an environment is created with explicit OptionSettings, DescribeConfigurationSettings for that environment returns each of those settings in the option list in its own namespace (e.g. an aws:elasticbeanstalk:application:environment environment-variable option and an aws:elasticbeanstalk:container:<platform> option) with OptionSource {Origin: API, Identifier: API} — the marker that the value came from the create/update request rather than from the platform. The namespaces and option names there are values taken from the request.
Emulator: those positions instead hold aws:cloudformation:template:parameter entries (StaticFiles, EnvironmentVariables, AppSource), with OptionSource '' or {Origin: Service, Identifier: Service}; the API-supplied options are not present with Origin=API anywhere the comparison reaches, and the surrounding list order differs from AWS's. Paths: ConfigurationSettings.member.OptionSettingDetails.member[1..].{Namespace,OptionName,OptionSource} — value_mismatch on Namespace/OptionName and type_mismatch on OptionSource (expected {'Identifier': 'API', 'Origin': 'API'}, got '').
Why: a client that sets an option at CreateEnvironment and then reads the configuration back cannot confirm the option took effect, and cannot distinguish its own overrides from platform defaults — so config-drift checks and idempotent apply loops either loop forever or conclude the setting was never applied.
Fix: the DescribeConfigurationSettings handler's projection for an environment, and the environment state that records applied option settings: persist request-supplied OptionSettings on the environment and emit them with OptionSource Origin/Identifier = API, in the same namespace ordering as the rest of the option list, instead of substituting aws:cloudformation:template:parameter placeholders.
Traces: elasticbeanstalk-environment-create-option-setting-reflected#task#5.

Neither cause is covered by an open issue. The nearest open elasticbeanstalk issues are about environment CNAME/EndpointURL shape (20261128T223121Z..., 20261126T073353Z...), the ListPlatformBranches catalog (20261129T204708Z...) and the option CATALOG omission used by CloudFormation (20261124T160907Z...) — none of them touches the DescribeConfigurationSettings option-setting projection, its ResourceName or its OptionSource attribution.

## Evidence
Replay of simparity-wire-aws-v1 (19 fixtures, 157 steps, 151 passed, 6 mismatched, score 96.2%).

Cause 1 — fixture elasticbeanstalk-configuration-template-lifecycle-and-validation, step task#6 (also task#9), DescribeConfigurationSettings, expected 200 / actual 200, verdict mismatch:
  $...ConfigurationSettings.member.OptionSettingDetails.member[14]: missing (expected {'OptionSource': '', 'Namespace': 'aws:ec2:vpc', 'ResourceName': 'AWSEBSecurityGroup', 'OptionName': 'VPCId'}, got {'Namespace': 'aws:autoscaling:launchconfiguration', 'OptionName': 'DisableIMDSv1', 'OptionSource': {'Identifier': 'Service', 'Origin': 'Service'}})
  $...OptionSettingDetails.member[15]: missing (expected {'OptionSource': {'Identifier': 'Service', 'Origin': 'Service'}, 'Namespace': 'aws:autoscaling:trigger', 'ResourceName': 'AWSEBAutoScalingScaleDownPolicy', 'OptionName': 'LowerBreachScaleIncrement'}, got {'Namespace': 'aws:autoscaling:launchconfiguration', 'OptionName': 'EC2KeyName', 'OptionSource': ''})
  $...OptionSettingDetails.member[16]: missing (expected {'OptionSource': {'Identifier': '<template-name-from-request>', 'Origin': 'SavedConfig'}, 'Namespace': 'aws:autoscaling:asg', 'ResourceName': 'AWSEBAutoScalingGroup', 'OptionName': 'MinSize'}, got {'Namespace': 'aws:autoscaling:launchconfiguration', 'OptionName': 'IamInstanceProfile', 'OptionSource': {'Identifier': 'Service', 'Origin': 'Service'}})
  $...OptionSettingDetails.member[17]: missing (expected {'OptionSource': {'Identifier': 'Service', 'Origin': 'Service'}, 'Namespace': 'aws:autoscaling:asg', 'ResourceName': 'AWSEBAutoScalingGroup', 'OptionName': 'Cooldown'}, got {'Namespace': 'aws:autoscaling:launchconfiguration', 'OptionName': 'ImageId', 'OptionSource': ''})
  ... the cluster's divergence key lists >150 diverging paths under OptionSettingDetails.member[14..113] and OptionSettings.member[0..117], including .Value mismatches (members 16, 69, 74, 79, 96).

Cause 2 — fixture elasticbeanstalk-environment-create-option-setting-reflected, step task#5, DescribeConfigurationSettings, expected 200 / actual 200, verdict mismatch:
  $...OptionSettingDetails.member[1].OptionSource: type_mismatch (expected {'Identifier': 'API', 'Origin': 'API'}, got '')
  $...OptionSettingDetails.member[1].Namespace: value_mismatch (expected 'aws:elasticbeanstalk:application:environment', got 'aws:cloudformation:template:parameter')
  $...OptionSettingDetails.member[1].OptionName: value_mismatch (expected 'SPRING_PROFILES_ACTIVE', got 'StaticFiles')
  $...OptionSettingDetails.member[2].Namespace: value_mismatch (expected 'aws:elasticbeanstalk:container:python', got 'aws:cloudformation:template:parameter')
  $...OptionSettingDetails.member[2].OptionName: value_mismatch (expected 'NumThreads', got 'EnvironmentVariables')
  $...OptionSettingDetails.member[3].OptionSource: type_mismatch (expected '', got {'Identifier': 'Service', 'Origin': 'Service'})
  $...OptionSettingDetails.member[3].OptionName: value_mismatch (expected 'StaticFiles', got 'AppSource')
  $...OptionSettingDetails.member[4].Namespace: value_mismatch (expected 'aws:elasticbeanstalk:container:python', got 'aws:cloudformation:template:parameter')

Smithy consulted (services/service-com-amazonaws-elasticbeanstalk-awselasticbeanstalkservice): DescribeConfigurationSettings input {ApplicationName required @length 1..100, TemplateName @length 1..100, EnvironmentName @length 4..40}, output ConfigurationSettings: list<ConfigurationSettingsDescription>; ConfigurationSettingsDescription.OptionSettings: list<ConfigurationOptionSetting>; ConfigurationOptionSetting{ResourceName @length 1..256, Namespace, OptionName, Value}; error TooManyBucketsException (400). OptionSettingDetails/OptionSource are NOT modeled — recorded behavior only.

## Steps to Reproduce
Cause 1: replay fixture elasticbeanstalk-configuration-template-lifecycle-and-validation against the emulator and stop at step task#6 (task#9 repeats it). The fixture creates an application, creates a configuration template that pins option settings (e.g. aws:autoscaling:asg MinSize), then calls DescribeConfigurationSettings with ApplicationName + TemplateName. Compare the returned ConfigurationSettings.member.OptionSettings / OptionSettingDetails list element-by-element against the recording: the emulator's list has different membership and order, omits ResourceName on resource-bound options (AWSEBSecurityGroup, AWSEBAutoScalingScaleDownPolicy, AWSEBAutoScalingGroup), and reports template-pinned values with OptionSource {Origin: Service} or '' instead of {Origin: SavedConfig, Identifier: <template name>}.

Cause 2: replay fixture elasticbeanstalk-environment-create-option-setting-reflected and stop at step task#5. The fixture calls CreateEnvironment with explicit OptionSettings (an aws:elasticbeanstalk:application:environment environment variable and an aws:elasticbeanstalk:container:python option), then calls DescribeConfigurationSettings with ApplicationName + EnvironmentName. The request-supplied options do not appear with OptionSource {Origin: API, Identifier: API}; aws:cloudformation:template:parameter entries occupy those positions instead.

## Resolution

Both causes are the one projection, so both are fixed as one rule, in two halves:

* an option that configures ONE named resource of the Amazon CloudFormation stack
  Elastic Beanstalk builds for an environment is now reported bound to that
  resource — `ResourceName` carries the resource's logical id in the settings
  list and in the per-option detail alike — and an option that configures no
  single one of them carries none, because `ResourceName` names one resource. The
  binding is the OPTION's, not something a caller has to send, so a client can now
  address a resource-scoped option; and a setting written BACK on the resource a
  read reported is the same setting rather than a second one, which is what makes
  a template round trip (describe, edit, `UpdateConfigurationTemplate`) keep the
  resource binding instead of doubling the option.
* `OptionSource` now names the LAYER of the configuration chain the value came
  from, identified by that layer's own name: the saved configuration itself
  (`Origin SavedConfig`, `Identifier` the template's name, taken from the stored
  template) where the set being read is a template that holds the setting, the API
  where a request wrote it onto a running environment or its draft, the service for
  a value the platform version put there, and no layer at all where nothing has
  filled the option. Before this, a value a saved configuration pinned was
  reported as the API's, so a client could not tell a template's own settings from
  the platform defaults around them.

The report's Cause 2 claim that an option supplied at `CreateEnvironment` does not
come back is the positional reading of a list diff rather than emulator behaviour,
and is left standing here so it is not re-filed: such an option IS in the set at
the value the request set, attributed `{API, API}`, asserted over the wire by
`tests/all/option_setting_resource_binding.rs` and
`tests/all/effective_configuration_option_set.rs`. The report's "build the full
namespace-ordered option set" is contradicted by the recording it cites: the
recorded sequence interleaves namespaces (a template parameter at index 0 and 2, a
platform property at 5, more parameters at 7, 9, 11, 13, then `aws:ec2:vpc`,
`aws:autoscaling:trigger` and `aws:autoscaling:asg` at 14-17), so it is neither
namespace-ordered nor alphabetical.

What the replay still reports, left here so the gap is not lost: the element-wise
comparison of the two lists still diverges, and what remains of it is NOT a rule of
the composition, the binding or the attribution. It is (a) AWS's own ORDER for the
list, which is internal to the service — the model declares
`ConfigurationOptionSettingsList` as a plain list with no ordering, AWS documents
none, and the recorded sequence above follows no rule this emulator can state; and
(b) the CONTENT of the per-platform-version option catalog AWS publishes, a handful
of options the recorded version defines which this catalog does not, which is the
subject of the open issue
`20261124T160907Z-cloudformation-elasticbeanstalk-elastic-beanstalk-option-catalog-omits-aws-autoscaling-launchconfiguration.md`.
Since the comparison is positional, every entry after the first difference in order
is reported as diverging, including the `OptionSettings.member[*].Value` paths at
those positions.
