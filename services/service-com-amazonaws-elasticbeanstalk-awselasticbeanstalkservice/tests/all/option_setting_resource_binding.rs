// SPDX-License-Identifier: CC0-1.0

//! Which RESOURCE each option of a configuration set is set on, and which LAYER
//! its value came from, driven end to end over this service's awsQuery surface.
//!
//! RULE under test, two halves of the same projection:
//!
//! * an option that configures ONE named resource of the Amazon CloudFormation
//!   stack Elastic Beanstalk builds for an environment is reported bound to that
//!   resource — `ResourceName` carries the resource's logical id, in the settings
//!   list and in the per-option detail alike — and an option that configures no
//!   single one of them carries none; a setting a client writes back with the
//!   resource a read reported is the SAME setting, not a second one;
//! * `OptionSource` names the layer of the configuration chain the value came
//!   from, identified by that layer's own name: the saved configuration where the
//!   set being read is a template that holds the setting (`SavedConfig` with the
//!   template's name), the API where a request wrote it onto a running
//!   environment, and the service for a value the platform version put there.
//!
//! So a client can address a resource-scoped option (it has the resource to send
//! back) and can tell the settings a saved configuration PINS from the platform
//! defaults around them.
//!
//! RECORDED BEHAVIOUR, not modelled: `ConfigurationOptionSetting$ResourceName`
//! is modelled ("a unique resource name for the configuration option setting")
//! but WHICH resource each option binds to is not, and neither
//! `OptionSettingDetails` nor `OptionSource` is in the model at all — both come
//! from the `DescribeConfigurationSettings` answers in this project's recorded
//! corpus. The table below therefore states the bindings here rather than reading
//! them from the service, so a service that binds an option to another resource
//! fails these tests.
//!
//! Each row of that table is a different point in the class: a namespace whose
//! whole option set configures one resource, a namespace whose options are spread
//! across four resources of the stack (the two scaling policies and the two
//! alarms the Auto Scaling trigger drives), one option of a namespace bound where
//! its siblings are not, and options bound to no resource at all.
//!
//! The HTTP harness (`Emulator`) is `all/lifecycle.rs`'s, the option encoders and
//! the settings reader are `all/configuration_templates.rs`'s and the detail
//! reader is `all/effective_configuration_option_set.rs`'s, so nothing here
//! reaches into the store and no second copy of any of them can drift.

use crate::configuration_templates::{
    as_params, created, option_params, published_stack_of_category,
    reported_options as reported_settings,
};
use crate::effective_configuration_option_set::{only_set, reported_details, ReportedSource};
use crate::lifecycle::{Answer, Emulator};
use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The application every configuration set below belongs to.
const APPLICATION: &str = "resource-binding-app";

/// The Auto Scaling group namespace, whose every option configures the group.
const ASG: &str = "aws:autoscaling:asg";
/// The trigger namespace, whose options are spread across the two scaling
/// policies and the two alarms that drive the group.
const TRIGGER: &str = "aws:autoscaling:trigger";

/// One row: the option, and the logical id of the stack resource it is set on —
/// the empty string where it is set on no single resource of that stack.
///
/// The logical ids are the ones Elastic Beanstalk's environment stack gives those
/// resources; the recorded answers bind the group's options, the scale-in policy
/// and the security group, and the rest of the table follows the same rule for
/// the resources that stack holds.
const BINDINGS: &[(&str, &str, &str)] = &[
    (ASG, "MinSize", "AWSEBAutoScalingGroup"),
    (ASG, "MaxSize", "AWSEBAutoScalingGroup"),
    (ASG, "Cooldown", "AWSEBAutoScalingGroup"),
    (ASG, "Availability Zones", "AWSEBAutoScalingGroup"),
    (
        TRIGGER,
        "UpperBreachScaleIncrement",
        "AWSEBAutoScalingScaleUpPolicy",
    ),
    (
        TRIGGER,
        "LowerBreachScaleIncrement",
        "AWSEBAutoScalingScaleDownPolicy",
    ),
    (TRIGGER, "UpperThreshold", "AWSEBCloudwatchAlarmHigh"),
    (TRIGGER, "LowerThreshold", "AWSEBCloudwatchAlarmLow"),
    // An option of that namespace which configures BOTH alarms, so it names
    // neither: `ResourceName` names one resource.
    (TRIGGER, "Period", ""),
    (TRIGGER, "MeasureName", ""),
    ("aws:elb:healthcheck", "Interval", "AWSEBLoadBalancer"),
    ("aws:elb:healthcheck", "Target", "AWSEBLoadBalancer"),
    ("aws:elb:loadbalancer", "CrossZone", "AWSEBLoadBalancer"),
    (
        "aws:elb:loadbalancer",
        "LoadBalancerHTTPPort",
        "AWSEBLoadBalancer",
    ),
    // The VPC the environment runs in is named on the security group the service
    // creates inside it; the rest of that namespace is set on no single resource.
    ("aws:ec2:vpc", "VPCId", "AWSEBSecurityGroup"),
    ("aws:ec2:vpc", "Subnets", ""),
    ("aws:ec2:vpc", "ELBScheme", ""),
    // The environment as a whole, the deployment, the instances and the stack's
    // own parameters are bound to no single resource of it.
    ("aws:autoscaling:launchconfiguration", "InstanceType", ""),
    ("aws:elasticbeanstalk:command", "BatchSize", ""),
    ("aws:elasticbeanstalk:environment", "EnvironmentType", ""),
    (
        "aws:cloudformation:template:parameter",
        "InstanceTypeFamily",
        "",
    ),
];

/// Which kind of configuration set a case reads, with the action that creates one
/// and the member that names it on the create and on the read.
#[derive(Clone, Copy)]
enum SetKind {
    /// A saved configuration: `CreateConfigurationTemplate`.
    Template,
    /// The configuration of a running environment: `CreateEnvironment`.
    Environment,
}

impl SetKind {
    fn request(self) -> (&'static str, &'static str) {
        match self {
            Self::Template => ("CreateConfigurationTemplate", "TemplateName"),
            Self::Environment => ("CreateEnvironment", "EnvironmentName"),
        }
    }
}

/// Create the configuration set `name` of kind `kind` with the settings
/// `written`, then read it back, and answer the one configuration-settings
/// description the read carries.
async fn configuration_set(
    emulator: &Emulator,
    kind: SetKind,
    name: &str,
    written: &[(&str, &str, &str, &str)],
    case: &str,
) -> Answer {
    let stack = published_stack_of_category("Python").name();
    let (action, identifier) = kind.request();
    let mut params: Vec<(String, String)> = vec![
        ("ApplicationName".to_string(), APPLICATION.to_string()),
        (identifier.to_string(), name.to_string()),
        ("SolutionStackName".to_string(), stack),
    ];
    params.extend(option_params(written));
    created(emulator, action, &as_params(&params)).await;
    let read = created(
        emulator,
        "DescribeConfigurationSettings",
        &[("ApplicationName", APPLICATION), (identifier, name)],
    )
    .await;
    only_set(&read, case)
}

#[tokio::test]
async fn every_option_is_reported_on_the_stack_resource_it_is_set_on() {
    let emulator = Emulator::new();
    created(
        &emulator,
        "CreateApplication",
        &[("ApplicationName", APPLICATION)],
    )
    .await;

    // Both kinds of configuration set are read, and the written settings name no
    // resource of their own: the binding is the OPTION's, not something a caller
    // has to send.
    for (kind, name, case) in [
        (
            SetKind::Template,
            "bound-template",
            "a saved configuration template",
        ),
        (
            SetKind::Environment,
            "bound-env",
            "a running environment's configuration",
        ),
    ] {
        let written = [
            (ASG, "MinSize", "2", ""),
            (TRIGGER, "LowerThreshold", "1500000", ""),
        ];
        let set = configuration_set(&emulator, kind, name, &written, case).await;
        let settings = reported_settings(&set);
        let details = reported_details(&set);

        for (namespace, option_name, resource) in BINDINGS {
            let reported = settings
                .iter()
                .find(|(reported_namespace, reported_name, _, _)| {
                    (reported_namespace.as_str(), reported_name.as_str())
                        == (*namespace, *option_name)
                })
                .unwrap_or_else(|| {
                    panic!(
                        "case {case:?}: expected {namespace}/{option_name} in the resolved set, \
                         got {}",
                        set.body
                    )
                });
            assert_eq!(
                reported.3, *resource,
                "case {case:?}: expected {namespace}/{option_name} set on {resource:?}, got \
                 {:?}",
                reported.3
            );
            let detailed = details
                .iter()
                .find(|((detail_namespace, detail_name, _), _)| {
                    (detail_namespace.as_str(), detail_name.as_str()) == (*namespace, *option_name)
                })
                .map(|((_, _, detail_resource), _)| detail_resource.clone());
            assert_eq!(
                detailed.as_deref(),
                Some(*resource),
                "case {case:?}: expected the detail of {namespace}/{option_name} on \
                 {resource:?}, got {detailed:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_setting_written_back_on_the_resource_a_read_reported_is_the_same_setting() {
    let emulator = Emulator::new();
    created(
        &emulator,
        "CreateApplication",
        &[("ApplicationName", APPLICATION)],
    )
    .await;

    let case = "a template whose setting is written back on its reported resource";
    let template = "round-trip-template";
    let set = configuration_set(
        &emulator,
        SetKind::Template,
        template,
        &[(ASG, "MinSize", "2", "")],
        case,
    )
    .await;
    let reported = reported_settings(&set)
        .into_iter()
        .find(|(namespace, option_name, _, _)| {
            (namespace.as_str(), option_name.as_str()) == (ASG, "MinSize")
        })
        .unwrap_or_else(|| panic!("case {case:?}: expected the written option in the set"));
    assert!(
        !reported.3.is_empty(),
        "case {case:?}: this option is set on a resource, so the read names it, got {reported:?}"
    );

    // The settings a read reported, sent back verbatim at a new value.
    let written_back = [(ASG, "MinSize", "5", reported.3.as_str())];
    let mut params: Vec<(String, String)> = vec![
        ("ApplicationName".to_string(), APPLICATION.to_string()),
        ("TemplateName".to_string(), template.to_string()),
    ];
    params.extend(option_params(&written_back));
    created(
        &emulator,
        "UpdateConfigurationTemplate",
        &as_params(&params),
    )
    .await;

    let read = created(
        &emulator,
        "DescribeConfigurationSettings",
        &[
            ("ApplicationName", APPLICATION),
            ("TemplateName", template),
        ],
    )
    .await;
    let set = only_set(&read, case);
    let minimums: Vec<(String, String, String, String)> = reported_settings(&set)
        .into_iter()
        .filter(|(namespace, option_name, _, _)| {
            (namespace.as_str(), option_name.as_str()) == (ASG, "MinSize")
        })
        .collect();
    assert_eq!(
        minimums.len(),
        1,
        "case {case:?}: writing a setting back on the resource the read named must not double \
         it, got {minimums:?}"
    );
    assert_eq!(
        (minimums[0].2.as_str(), minimums[0].3.as_str()),
        ("5", reported.3.as_str()),
        "case {case:?}: expected the option in force at the value written back, on the same \
         resource, got {minimums:?}"
    );
}

#[tokio::test]
async fn a_setting_is_attributed_to_the_layer_of_the_set_that_holds_it() {
    let emulator = Emulator::new();
    created(
        &emulator,
        "CreateApplication",
        &[("ApplicationName", APPLICATION)],
    )
    .await;

    // The same two settings on each kind of set, so only the LAYER differs: a
    // saved configuration holds its own, an environment holds what a request
    // deployed onto it.
    let written = [
        (ASG, "MinSize", "3", ""),
        (
            "aws:elasticbeanstalk:application:environment",
            "STAGE",
            "qa",
            "",
        ),
    ];
    for (kind, name, case, expected) in [
        (
            SetKind::Template,
            "attributed-template",
            "a saved configuration template holds the setting",
            ReportedSource::Named(
                "attributed-template".to_string(),
                eb::state::OPTION_SOURCE_SAVED_CONFIG.to_string(),
            ),
        ),
        (
            SetKind::Template,
            "second-attributed-template",
            "a second template, identified by ITS own name",
            ReportedSource::Named(
                "second-attributed-template".to_string(),
                eb::state::OPTION_SOURCE_SAVED_CONFIG.to_string(),
            ),
        ),
        (
            SetKind::Environment,
            "attributed-env",
            "a request deployed the setting onto a running environment",
            ReportedSource::Named(
                eb::state::OPTION_SOURCE_API.to_string(),
                eb::state::OPTION_SOURCE_API.to_string(),
            ),
        ),
    ] {
        let set = configuration_set(&emulator, kind, name, &written, case).await;
        let details = reported_details(&set);
        for (namespace, option_name, _, _) in &written {
            let source = details
                .iter()
                .find(|((detail_namespace, detail_name, _), _)| {
                    (detail_namespace.as_str(), detail_name.as_str()) == (*namespace, *option_name)
                })
                .map(|(_, source)| source.clone());
            assert_eq!(
                source.as_ref(),
                Some(&expected),
                "case {case:?}: expected {namespace}/{option_name} attributed to {expected:?}, \
                 got {source:?}"
            );
        }

        // An option the set does NOT hold is the platform version's own,
        // whichever kind of set is read: the layer is about who holds the
        // setting, not about the operation that answered.
        let untouched = details
            .iter()
            .find(|((namespace, option_name, _), _)| {
                (namespace.as_str(), option_name.as_str()) == (ASG, "Cooldown")
            })
            .map(|(_, source)| source.clone());
        assert_eq!(
            untouched,
            Some(ReportedSource::Named(
                eb::state::OPTION_SOURCE_SERVICE.to_string(),
                eb::state::OPTION_SOURCE_SERVICE.to_string(),
            )),
            "case {case:?}: an option nobody set is the platform version's own, got {untouched:?}"
        );
    }
}
