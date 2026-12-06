// SPDX-License-Identifier: CC0-1.0

//! The parameters of the environment STACK a platform version builds, as a read
//! of a configuration set reports them, driven end to end over this service's
//! awsQuery surface.
//!
//! RULE under test: every parameter of the stack a platform version builds for
//! an environment is in the configuration set for that version, and each is
//! attributed to the layer it is OWED to — the service, which is what fills a
//! parameter it derives for the stack itself, whatever value stands behind it;
//! the API, where the configuration set holds the parameter because a request
//! wrote it; and no layer at all for a parameter whose content the
//! CONFIGURATION provides while the configuration provides none.
//!
//! So a client that reads a template's or an environment's settings finds the
//! whole `aws:cloudformation:template:parameter` namespace there, and can tell
//! the parameters the service filled from the ones it set itself — which is how
//! tooling decides what to re-send on an update.
//!
//! RECORDED BEHAVIOUR, not modelled: neither the namespace's membership nor
//! `OptionSettingDetails`/`OptionSource` is in the Smithy model
//! (`ConfigurationSettingsDescription.OptionSettings` is a
//! `ConfigurationOptionSettingsList` of `ConfigurationOptionSetting
//! {ResourceName, Namespace, OptionName, Value}`), so the parameters named
//! below and their attribution come from the `DescribeConfigurationSettings`
//! answers in this project's recorded corpus, and the VALUES in force for the
//! two the service derives are the platform's documented ones.
//!
//! The HTTP harness (`Emulator`) is `all/lifecycle.rs`'s, the option encoders
//! are `all/configuration_templates.rs`'s and the readers of the two reported
//! lists are `all/effective_configuration_option_set.rs`'s, so nothing here
//! reaches into the store and no second copy of any of them can drift.
//!
//! Each row is a different point in the class: which runtime the platform
//! version runs (each supplies properties of its own), whether the set is a
//! saved template or a running environment's configuration, and what the
//! configuration itself writes — nothing, a property the catalogue does not
//! define, an option it does, and one of the stack parameters itself.

use crate::configuration_templates::{
    as_params, bound_resource, created, option_params, published_stack_of_category,
};
use crate::effective_configuration_option_set::{
    only_set, reported_details, reported_settings, ReportedSource,
};
use crate::lifecycle::Emulator;
use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

/// The application every configuration set below belongs to.
const APPLICATION: &str = "stack-parameter-app";

/// The namespace holding the parameters Elastic Beanstalk fills into the stack
/// it builds for an environment.
const TEMPLATE_PARAMETER: &str = "aws:cloudformation:template:parameter";

/// The namespace of the environment properties an application reads — options
/// the CALLER names, which the published catalogue therefore does not define.
const APP_ENV: &str = "aws:elasticbeanstalk:application:environment";

/// Every parameter of [`TEMPLATE_PARAMETER`] a read of a configuration set
/// carries, with whether the SERVICE is what fills it.
///
/// Source: the recorded `DescribeConfigurationSettings` answers named in this
/// suite's module docs. Five of the six are parameters the service derives for
/// the stack itself — the instance type's family, the environment properties it
/// passes to the application, the source of the application version it deploys,
/// the package of platform hooks its instances run and the port those instances
/// serve on — so each is owed to the service. The static-file mappings are the
/// ones the CONFIGURATION asks for, so that parameter is owed to no layer until
/// a configuration provides one.
const STACK_PARAMETERS: &[(&str, bool)] = &[
    ("InstanceTypeFamily", true),
    ("EnvironmentVariables", true),
    ("AppSource", true),
    ("HooksPkgUrl", true),
    ("InstancePort", true),
    ("StaticFiles", false),
];

/// The parameter whose content the configuration provides — the one entry of
/// [`STACK_PARAMETERS`] the service does not fill, named here so a row can write
/// it.
const STATIC_FILES: &str = "StaticFiles";

/// The port an environment's instances serve the requests its load balancer
/// forwards to them on, which is the value in force for the `InstancePort`
/// parameter: the documented default instance port of the published
/// configuration-option reference's load-balancer listener (`aws:elb:listener` /
/// `InstancePort`).
const DOCUMENTED_INSTANCE_PORT: &str = "80";

/// Which kind of configuration set a row creates, with the action that creates
/// one and the member that names it on the create and on the read.
enum SetKind {
    /// A saved configuration: `CreateConfigurationTemplate`.
    Template,
    /// The configuration of a running environment: `CreateEnvironment`.
    Environment,
}

impl SetKind {
    fn request(&self) -> (&'static str, &'static str) {
        match self {
            Self::Template => ("CreateConfigurationTemplate", "TemplateName"),
            Self::Environment => ("CreateEnvironment", "EnvironmentName"),
        }
    }
}

/// One row: the platform version the set is for, which kind of set it is, and
/// the settings the request writes on it as `(Namespace, OptionName, Value)`.
struct StackParameterCase {
    case: &'static str,
    /// The `platform_category` of the published platform version, so a row names
    /// a runtime rather than a catalogue index.
    category: &'static str,
    kind: SetKind,
    name: &'static str,
    written: Vec<(&'static str, &'static str, &'static str)>,
}

#[tokio::test]
async fn a_read_carries_every_stack_parameter_attributed_to_the_layer_that_fills_it() {
    let emulator = Emulator::new();
    created(
        &emulator,
        "CreateApplication",
        &[("ApplicationName", APPLICATION)],
    )
    .await;

    let rows = vec![
        StackParameterCase {
            case: "a template with nothing of its own",
            category: "Python",
            kind: SetKind::Template,
            name: "bare-parameters-template",
            written: Vec::new(),
        },
        StackParameterCase {
            case: "an environment that writes a property the catalogue does not define",
            category: "Python",
            kind: SetKind::Environment,
            name: "written-property-env",
            written: vec![(APP_ENV, "SPRING_PROFILES_ACTIVE", "prod")],
        },
        StackParameterCase {
            case: "a template that writes the static-file mappings parameter itself",
            category: "Go",
            kind: SetKind::Template,
            name: "mapped-parameters-template",
            written: vec![(TEMPLATE_PARAMETER, STATIC_FILES, "/static=static")],
        },
        StackParameterCase {
            case: "an environment on another runtime that writes a defaulted option",
            category: "Tomcat",
            kind: SetKind::Environment,
            name: "written-default-env",
            written: vec![("aws:autoscaling:asg", "MaxSize", "6")],
        },
    ];

    for StackParameterCase {
        case,
        category,
        kind,
        name,
        written,
    } in &rows
    {
        let stack = published_stack_of_category(category).name();
        let (action, identifier) = kind.request();
        let settings: Vec<(&str, &str, &str, &str)> = written
            .iter()
            .map(|(namespace, option_name, value)| (*namespace, *option_name, *value, ""))
            .collect();
        let mut params: Vec<(String, String)> = vec![
            ("ApplicationName".to_string(), APPLICATION.to_string()),
            (identifier.to_string(), (*name).to_string()),
            ("SolutionStackName".to_string(), stack.clone()),
        ];
        params.extend(option_params(&settings));
        created(&emulator, action, &as_params(&params)).await;

        let described = created(
            &emulator,
            "DescribeConfigurationSettings",
            &[("ApplicationName", APPLICATION), (identifier, name)],
        )
        .await;
        let set = only_set(&described, case);
        let reported = reported_settings(&set);
        let details = reported_details(&set);

        // The namespace carries exactly the parameters of the stack the
        // platform version builds: none missing, and none the service does not
        // put there.
        let mut parameters: Vec<&str> = reported
            .keys()
            .filter(|(namespace, _, _)| namespace == TEMPLATE_PARAMETER)
            .map(|(_, option_name, _)| option_name.as_str())
            .collect();
        parameters.sort_unstable();
        let mut expected_parameters: Vec<&str> = STACK_PARAMETERS
            .iter()
            .map(|(parameter, _)| *parameter)
            .collect();
        expected_parameters.sort_unstable();
        assert_eq!(
            parameters, expected_parameters,
            "case {case:?}: expected the stack's parameters, got {}",
            set.body
        );

        // Each of them is attributed to the layer it is owed to.
        for (parameter, filled_by_the_service) in STACK_PARAMETERS {
            let key = (
                TEMPLATE_PARAMETER.to_string(),
                (*parameter).to_string(),
                String::new(),
            );
            let written_here = written.iter().any(|(namespace, option_name, _)| {
                *namespace == TEMPLATE_PARAMETER && option_name == parameter
            });
            let named = |layer: &str| ReportedSource::Named(layer.to_string(), layer.to_string());
            let expected = if written_here {
                // The layer that HOLDS the parameter: the saved configuration
                // itself where the set being read is one, the API where a
                // request wrote it onto the environment.
                match kind {
                    SetKind::Template => ReportedSource::Named(
                        (*name).to_string(),
                        eb::state::OPTION_SOURCE_SAVED_CONFIG.to_string(),
                    ),
                    SetKind::Environment => named(eb::state::OPTION_SOURCE_API),
                }
            } else if *filled_by_the_service {
                named(eb::state::OPTION_SOURCE_SERVICE)
            } else {
                ReportedSource::NamesNothing
            };
            let reported_source = details
                .iter()
                .find(|(detail_key, _)| detail_key == &key)
                .map(|(_, source)| source.clone());
            assert_eq!(
                reported_source,
                Some(expected.clone()),
                "case {case:?}: expected {parameter} owed to {expected:?}, got {reported_source:?}"
            );
        }

        // The two parameters the service DERIVES are in force at the value it
        // derives: the port the instances serve on, and the family of the
        // instance type the configuration runs on — the part of that type's name
        // before its size.
        let in_force = |option_name: &str| {
            reported
                .get(&(
                    TEMPLATE_PARAMETER.to_string(),
                    option_name.to_string(),
                    String::new(),
                ))
                .cloned()
                .flatten()
        };
        assert_eq!(
            in_force("InstancePort").as_deref(),
            Some(DOCUMENTED_INSTANCE_PORT),
            "case {case:?}: expected the documented instance port in force, got {}",
            set.body
        );
        let instance_type = reported
            .get(&(
                "aws:autoscaling:launchconfiguration".to_string(),
                "InstanceType".to_string(),
                String::new(),
            ))
            .cloned()
            .flatten()
            .unwrap_or_default();
        let family = instance_type
            .split_once('.')
            .map_or(instance_type.as_str(), |(family, _)| family);
        assert_eq!(
            in_force("InstanceTypeFamily").as_deref(),
            Some(family),
            "case {case:?}: expected the family of {instance_type:?} in force, got {}",
            set.body
        );
        // A parameter the configuration wrote is in force at the value it wrote.
        for (namespace, option_name, value) in written {
            assert_eq!(
                reported
                    .get(&(
                        (*namespace).to_string(),
                        (*option_name).to_string(),
                        bound_resource(namespace, option_name)
                    ))
                    .cloned()
                    .flatten()
                    .as_deref(),
                Some(*value),
                "case {case:?}: expected the written {namespace}/{option_name} at {value:?}, \
                 got {}",
                set.body
            );
        }

        // The attribution did not become "everything is the service's": an
        // option the platform version DEFINES without defaulting, and without
        // filling a value into, is still owed to no layer.
        assert!(
            details.iter().any(|((namespace, _, _), source)| {
                namespace != TEMPLATE_PARAMETER && source == &ReportedSource::NamesNothing
            }),
            "case {case:?}: expected a defined option owed to no layer, got {}",
            set.body
        );
    }
}
