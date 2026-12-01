// SPDX-License-Identifier: CC0-1.0

//! FireLens log ROUTING: where the output of a container whose log driver is `awsfirelens`
//! goes, and the record the task's log router makes of each line it routes.
//!
//! # The rule this module implements
//!
//! `LogConfiguration$logDriver` [`LOG_DRIVER_AWSFIRELENS`] does not deliver a container's
//! output itself: it hands that container's standard output and standard error to the task's
//! LOG ROUTER — the container carrying a `firelensConfiguration`, which is "used to specify
//! and configure a log router for container logs" — and the routed container's own
//! `logConfiguration$options` ("the configuration options to send to the log driver") are the
//! OUTPUT PLUGIN that router is configured with. So the lines of such a container are
//! delivered to the destination its own options name, by the router, rather than to a stream
//! of the container's own ([`routed_delivery`]).
//!
//! What the router delivers is a RECORD rather than the bare line. The log driver the routed
//! container's output reaches the router through is the one that forwards a record per line,
//! so each record carries the line under [`RECORD_LOG_KEY`], the stream it was written on
//! under [`RECORD_SOURCE_KEY`] ([`ContainerStream`]), and the container it came from
//! ([`RECORD_CONTAINER_ID_KEY`], [`RECORD_CONTAINER_NAME_KEY`]). On top of those Amazon ECS
//! "adds additional fields in your log entries which can be used to identify the source of the
//! logs as well as filter the logs by task or container metadata" — the cluster, the task and
//! the revision the container belongs to ([`ECS_METADATA_KEYS`]) — and a log router whose own
//! `firelensConfiguration` options turn that off
//! (`"options":{"enable-ecs-log-metadata":"true|false", …}`, [`OPTION_ENABLE_ECS_LOG_METADATA`])
//! delivers the driver's own fields alone.
//!
//! An output plugin configured with a [`OPTION_LOG_KEY`] sends ONE field of that record
//! instead of the record: by default the whole record is sent, and naming a key sends the value
//! of that key alone.
//!
//! # What is NOT routed
//!
//! The output plugin this module delivers through is the one whose destination this emulator
//! holds: the CloudWatch Logs plugin ([`CLOUDWATCH_PLUGIN_NAMES`]), whose options name the log
//! group, the log stream and the Region the records go to. A configuration naming any other
//! plugin names a destination outside this store, and one that names no plugin, no log group or
//! neither a stream nor a stream prefix describes no delivery at all — in each case the routed
//! container's lines are delivered NOWHERE rather than to a place nothing backs, exactly as an
//! `awslogs` configuration naming no log group delivers nothing
//! ([`super::container_logs::AwsLogsTarget::resolve`]). The container itself runs either way:
//! what it wrote is its own, and only the delivery is withheld.

use std::collections::BTreeMap;
use std::collections::HashMap;

use crate::ops::types::{ContainerDefinition, FirelensConfiguration, LogConfiguration};

use super::*;

/// The option of a routed container's `logConfiguration` naming the output PLUGIN its records
/// are sent through, which is the first thing an output section of a log router's configuration
/// states.
const OPTION_PLUGIN_NAME: &str = "Name";

/// The output plugins that deliver to CloudWatch Logs, by the names a log router's configuration
/// names them under — the destination this store holds, and so the one delivery this module
/// performs.
const CLOUDWATCH_PLUGIN_NAMES: [&str; 2] = ["cloudwatch", "cloudwatch_logs"];

/// The option naming the log GROUP those records go to.
const OPTION_LOG_GROUP_NAME: &str = "log_group_name";

/// The option naming the log STREAM they go to.
const OPTION_LOG_STREAM_NAME: &str = "log_stream_name";

/// The option naming a PREFIX the stream's name is built from instead: the prefix with the tag
/// the records carry appended to it ([`firelens_tag`]).
const OPTION_LOG_STREAM_PREFIX: &str = "log_stream_prefix";

/// The option naming the Region the log group lives in; the Region the task was launched in
/// when the configuration names none.
const OPTION_REGION: &str = "region";

/// The option that has the plugin create the log GROUP as well as the stream.
const OPTION_AUTO_CREATE_GROUP: &str = "auto_create_group";

/// The option naming the ONE field of each record the plugin sends, instead of the record.
const OPTION_LOG_KEY: &str = "log_key";

/// The option of a log ROUTER's own `firelensConfiguration` that turns the ECS metadata on each
/// record off: `"options":{"enable-ecs-log-metadata":"true|false", …}`
/// (`FirelensConfiguration$options`).
const OPTION_ENABLE_ECS_LOG_METADATA: &str = "enable-ecs-log-metadata";

/// The value one of those options is TRUE at: a router's and a plugin's options are the strings
/// a task definition carries.
const OPTION_TRUE: &str = "true";

/// The value [`OPTION_ENABLE_ECS_LOG_METADATA`] turns the metadata OFF at.
const OPTION_FALSE: &str = "false";

/// The field of each record carrying the LINE the container wrote.
pub const RECORD_LOG_KEY: &str = "log";

/// The field carrying WHICH of the container's two streams it wrote that line on
/// ([`ContainerStream::named`]).
pub const RECORD_SOURCE_KEY: &str = "source";

/// The field carrying the id of the container that wrote it — `Container$runtimeId`, "the ID of
/// the Docker container", which is how the agent names the container it created.
pub const RECORD_CONTAINER_ID_KEY: &str = "container_id";

/// The field carrying that container's name.
pub const RECORD_CONTAINER_NAME_KEY: &str = "container_name";

/// The ECS metadata fields, in the order a record carries them: the cluster the task runs in,
/// the task itself, the revision it runs, and the Amazon EC2 instance hosting it — the last of
/// which only a task on capacity of its own has at all, so a record of a task hosted on no
/// container instance carries no such field.
pub const ECS_METADATA_KEYS: [&str; 4] = [
    "ecs_cluster",
    "ecs_task_arn",
    "ecs_task_definition",
    "ec2_instance_id",
];

/// What the records of one routed container carry about it: the container the lines were
/// written by, and the task it belongs to.
#[derive(Debug, Clone, Copy)]
pub struct RoutedContainer<'a> {
    /// `Container$runtimeId`, and the container's own id until the agent has reported one
    /// ([`RECORD_CONTAINER_ID_KEY`]).
    pub container_id: &'a str,
    /// The container's name, which is also what the tag of its records is built from
    /// ([`firelens_tag`]).
    pub container_name: &'a str,
    /// The id of the task it belongs to, the other half of that tag.
    pub task_id: &'a str,
    /// That task's ARN.
    pub task_arn: &'a str,
    /// The name of the cluster the task runs in.
    pub cluster_name: &'a str,
    /// The revision the task runs, as `family:revision` — the reference that names one.
    pub task_definition: &'a str,
    /// The Amazon EC2 instance of the container instance hosting the task, and `None` for a
    /// task hosted on none.
    pub ec2_instance_id: Option<&'a str>,
}

/// What the task's log router makes of each line it routes: the record's fields beside the line
/// itself, and the ONE field of it the output plugin was configured to send.
#[derive(Debug, Clone)]
pub struct FirelensRecords {
    /// The fields every record carries beside [`RECORD_LOG_KEY`] and [`RECORD_SOURCE_KEY`],
    /// which are the line's own: the container's id and name, and the ECS metadata when the
    /// router's configuration leaves it on.
    fields: BTreeMap<String, String>,
    /// [`OPTION_LOG_KEY`]: the one field of the record the plugin sends, and `None` for a
    /// plugin configured to send the whole record.
    log_key: Option<String>,
}

impl FirelensRecords {
    /// What the router delivers for ONE line the routed container wrote on `source`, and `None`
    /// for a plugin whose [`OPTION_LOG_KEY`] names a field the record does not carry — which is
    /// a key the plugin finds nothing under, so it sends nothing for that line.
    #[must_use]
    pub fn record_of(&self, line: &str, source: ContainerStream) -> Option<String> {
        let mut record = ::serde_json::Map::new();
        record.insert(RECORD_LOG_KEY.to_string(), line.into());
        record.insert(RECORD_SOURCE_KEY.to_string(), source.named().into());
        for (name, value) in &self.fields {
            record.insert(name.clone(), value.clone().into());
        }
        match self.log_key.as_deref() {
            Some(key) => record
                .get(key)
                .and_then(::serde_json::Value::as_str)
                .map(str::to_string),
            None => Some(::serde_json::Value::Object(record).to_string()),
        }
    }
}

/// The TAG the records of one routed container carry, which is what a stream PREFIX is completed
/// with ([`OPTION_LOG_STREAM_PREFIX`]): the container's name and the id of the task it belongs
/// to, the tagging Amazon ECS gives a routed container's logs.
#[must_use]
pub fn firelens_tag(container_name: &str, task_id: &str) -> String {
    format!("{container_name}-firelens-{task_id}")
}

/// The task's LOG ROUTER, as the `firelensConfiguration` it carries: the container of
/// `containers` configured as one ("the FireLens configuration for the container ... used to
/// specify and configure a log router for container logs"), and `None` for a task definition
/// holding no such container — one whose `awsfirelens` driver has no router to hand its output
/// to.
#[must_use]
pub fn task_log_router(containers: &[ContainerDefinition]) -> Option<&FirelensConfiguration> {
    containers
        .iter()
        .find_map(|container| container.firelens_configuration.as_ref())
}

/// Where the output of the container `container` goes when its `configuration` routes it through
/// the task's log `router`, and what each of its lines is delivered as — and `None` when that
/// configuration describes no delivery this store holds (see the module docs).
///
/// `launch_region` is the Region the task was launched in, which is where the log group is when
/// the plugin's options name no Region of their own.
#[must_use]
pub fn routed_delivery(
    configuration: Option<&LogConfiguration>,
    router: Option<&FirelensConfiguration>,
    container: &RoutedContainer<'_>,
    launch_region: &str,
) -> Option<(AwsLogsTarget, FirelensRecords)> {
    let configuration = configuration?;
    if configuration.log_driver != LOG_DRIVER_AWSFIRELENS {
        return None;
    }
    // Without a log router in the task there is nothing to route to: the driver hands the
    // container's output to that container, and a task holding none delivers nothing.
    let router = router?;
    let options = configuration.options.as_ref()?;
    let plugin = option(options, OPTION_PLUGIN_NAME)?;
    if !CLOUDWATCH_PLUGIN_NAMES
        .iter()
        .any(|named| named.eq_ignore_ascii_case(plugin))
    {
        return None;
    }
    let log_group = option(options, OPTION_LOG_GROUP_NAME)?.to_string();
    let region = match option(options, OPTION_REGION) {
        Some(region) if is_region_name(region) => region.to_string(),
        // A value that names no Region names no log store, and a DIFFERENT Region's store is
        // not quietly put in its place — the reading an `awslogs` delivery's own Region option
        // gets ([`super::container_logs`]).
        Some(_) => return None,
        None => launch_region.to_string(),
    };
    let log_stream = match option(options, OPTION_LOG_STREAM_NAME) {
        Some(name) => name.to_string(),
        None => {
            let prefix = option(options, OPTION_LOG_STREAM_PREFIX)?;
            format!(
                "{prefix}{}",
                firelens_tag(container.container_name, container.task_id)
            )
        }
    };
    let target = AwsLogsTarget {
        log_group,
        region,
        log_stream,
        create_group: option(options, OPTION_AUTO_CREATE_GROUP)
            .is_some_and(|value| value.eq_ignore_ascii_case(OPTION_TRUE)),
    };
    let records = FirelensRecords {
        fields: record_fields(router, container),
        log_key: option(options, OPTION_LOG_KEY).map(str::to_string),
    };
    Some((target, records))
}

/// The fields every record of `container` carries beside the line and the stream it was written
/// on: the container's own two, which the forwarding log driver puts there, and the ECS metadata
/// unless `router`'s configuration turned it off ([`OPTION_ENABLE_ECS_LOG_METADATA`]).
fn record_fields(
    router: &FirelensConfiguration,
    container: &RoutedContainer<'_>,
) -> BTreeMap<String, String> {
    let mut fields = BTreeMap::new();
    fields.insert(
        RECORD_CONTAINER_ID_KEY.to_string(),
        container.container_id.to_string(),
    );
    fields.insert(
        RECORD_CONTAINER_NAME_KEY.to_string(),
        container.container_name.to_string(),
    );
    if !ecs_log_metadata_enabled(router) {
        return fields;
    }
    let [cluster, task, definition, instance] = ECS_METADATA_KEYS;
    fields.insert(cluster.to_string(), container.cluster_name.to_string());
    fields.insert(task.to_string(), container.task_arn.to_string());
    fields.insert(definition.to_string(), container.task_definition.to_string());
    if let Some(ec2_instance_id) = container.ec2_instance_id {
        fields.insert(instance.to_string(), ec2_instance_id.to_string());
    }
    fields
}

/// Whether the log router `router` adds the ECS metadata to each record, which is what it does
/// unless its own options turn that off: [`OPTION_ENABLE_ECS_LOG_METADATA`] is stated as
/// `"true|false"`, so the metadata is on until the option spells the false of that pair.
fn ecs_log_metadata_enabled(router: &FirelensConfiguration) -> bool {
    router
        .options
        .as_ref()
        .and_then(|options| option(options, OPTION_ENABLE_ECS_LOG_METADATA))
        .is_none_or(|value| !value.eq_ignore_ascii_case(OPTION_FALSE))
}

/// The value the option `name` holds, read the way a log router reads its own configuration
/// keys: without regard to case, so a configuration spelling one as the plugin's documentation
/// does and one spelling it in another case configure the same thing.
fn option<'a>(options: &'a HashMap<String, String>, name: &str) -> Option<&'a str> {
    options
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A routed container's log configuration, delivering through the CloudWatch plugin with
    /// `extra` added to the plugin's options.
    fn routed(extra: &[(&str, &str)]) -> LogConfiguration {
        let mut options: HashMap<String, String> = [
            (OPTION_PLUGIN_NAME, "cloudwatch"),
            (OPTION_LOG_GROUP_NAME, "group"),
        ]
        .iter()
        .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
        .collect();
        for (name, value) in extra {
            options.insert((*name).to_string(), (*value).to_string());
        }
        LogConfiguration {
            log_driver: LOG_DRIVER_AWSFIRELENS.to_string(),
            options: Some(options),
            secret_options: None,
        }
    }

    /// A log router of the kind `fluentbit`, with `options` as its own configuration.
    fn router(options: &[(&str, &str)]) -> FirelensConfiguration {
        FirelensConfiguration {
            r#type: "fluentbit".to_string(),
            options: Some(
                options
                    .iter()
                    .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
                    .collect(),
            ),
        }
    }

    /// The container every row below routes the output of.
    fn container() -> RoutedContainer<'static> {
        RoutedContainer {
            container_id: "runtime-id",
            container_name: "app",
            task_id: "task-id",
            task_arn: "arn:aws:ecs:us-west-2:123456789012:task/cluster/task-id",
            cluster_name: "cluster",
            task_definition: "family:3",
            ec2_instance_id: None,
        }
    }

    /// RULE: the stream is the one the plugin's options name, and a configuration naming a
    /// PREFIX instead has the records' own tag appended to it.
    #[test]
    fn the_stream_is_named_or_built_from_the_prefix() {
        let cases: [(&[(&str, &str)], &str); 2] = [
            (&[(OPTION_LOG_STREAM_NAME, "named")], "named"),
            (
                &[(OPTION_LOG_STREAM_PREFIX, "from-")],
                "from-app-firelens-task-id",
            ),
        ];
        for (extra, expected) in cases {
            let resolved = routed_delivery(
                Some(&routed(extra)),
                Some(&router(&[])),
                &container(),
                "us-west-2",
            );
            let stream = resolved.as_ref().map(|(target, _)| target.log_stream.as_str());
            assert_eq!(
                stream,
                Some(expected),
                "case {extra:?}: expected the records to be delivered to stream {expected:?}, \
                 got {stream:?}"
            );
        }
    }

    /// One row of the metadata table: the case's name, the log router's own options, and
    /// whether a record then carries the ECS metadata.
    type MetadataRow<'a> = (&'a str, &'a [(&'a str, &'a str)], bool);

    /// RULE: each record carries the line and the stream it was written on, the container that
    /// wrote it, and the ECS metadata unless the router's own options turn that off.
    #[test]
    fn a_record_carries_the_line_and_the_metadata_the_router_adds() {
        let cases: [MetadataRow<'_>; 3] = [
            ("the default adds the metadata", &[], true),
            (
                "enable-ecs-log-metadata true adds it",
                &[(OPTION_ENABLE_ECS_LOG_METADATA, "true")],
                true,
            ),
            (
                "enable-ecs-log-metadata false leaves it off",
                &[(OPTION_ENABLE_ECS_LOG_METADATA, "false")],
                false,
            ),
        ];
        for (case, options, metadata) in cases {
            let (_, records) = routed_delivery(
                Some(&routed(&[(OPTION_LOG_STREAM_NAME, "stream")])),
                Some(&router(options)),
                &container(),
                "us-west-2",
            )
            .unwrap_or_else(|| panic!("case {case:?}: expected the configuration to route"));
            let written = records
                .record_of("a line", ContainerStream::StandardError)
                .unwrap_or_else(|| panic!("case {case:?}: expected a record for the line"));
            let record: ::serde_json::Value = ::serde_json::from_str(&written)
                .unwrap_or_else(|_| panic!("case {case:?}: expected JSON, got {written:?}"));
            assert_eq!(
                record[RECORD_LOG_KEY].as_str(),
                Some("a line"),
                "case {case:?}: expected the line under {RECORD_LOG_KEY}, got {written:?}"
            );
            assert_eq!(
                record[RECORD_SOURCE_KEY].as_str(),
                Some("stderr"),
                "case {case:?}: expected the stream under {RECORD_SOURCE_KEY}, got {written:?}"
            );
            assert_eq!(
                record[RECORD_CONTAINER_NAME_KEY].as_str(),
                Some("app"),
                "case {case:?}: expected the container's name in the record, got {written:?}"
            );
            assert_eq!(
                record["ecs_task_arn"].is_null(),
                !metadata,
                "case {case:?}: expected the ECS metadata present={metadata}, got {written:?}"
            );
        }
    }

    /// RULE: a plugin configured with a `log_key` sends the value of that field alone.
    #[test]
    fn a_log_key_sends_that_field_alone() {
        let cases: [(&str, Option<&str>); 3] = [
            (RECORD_LOG_KEY, Some("a line")),
            (RECORD_SOURCE_KEY, Some("stdout")),
            ("absent", None),
        ];
        for (key, expected) in cases {
            let (_, records) = routed_delivery(
                Some(&routed(&[
                    (OPTION_LOG_STREAM_NAME, "stream"),
                    (OPTION_LOG_KEY, key),
                ])),
                Some(&router(&[])),
                &container(),
                "us-west-2",
            )
            .unwrap_or_else(|| panic!("case {key:?}: expected the configuration to route"));
            let written = records.record_of("a line", ContainerStream::StandardOutput);
            assert_eq!(
                written.as_deref(),
                expected,
                "case {key:?}: expected the plugin to send {expected:?}, got {written:?}"
            );
        }
    }

    /// RULE: a configuration this store holds no destination for routes nowhere — another
    /// plugin, no plugin, no log group, no stream at all, and a driver that is not
    /// `awsfirelens`.
    #[test]
    fn a_configuration_without_a_destination_routes_nowhere() {
        let mut other_plugin = routed(&[(OPTION_LOG_STREAM_NAME, "stream")]);
        if let Some(options) = other_plugin.options.as_mut() {
            options.insert(OPTION_PLUGIN_NAME.to_string(), "firehose".to_string());
        }
        let mut no_group = routed(&[(OPTION_LOG_STREAM_NAME, "stream")]);
        if let Some(options) = no_group.options.as_mut() {
            options.remove(OPTION_LOG_GROUP_NAME);
        }
        let mut another_driver = routed(&[(OPTION_LOG_STREAM_NAME, "stream")]);
        another_driver.log_driver = LOG_DRIVER_AWSLOGS.to_string();
        let cases = [
            ("another plugin", other_plugin),
            ("no log group", no_group),
            ("no stream and no prefix", routed(&[])),
            ("another log driver", another_driver),
        ];
        for (case, configuration) in cases {
            let resolved = routed_delivery(
                Some(&configuration),
                Some(&router(&[])),
                &container(),
                "us-west-2",
            );
            assert!(
                resolved.is_none(),
                "case {case:?}: expected no delivery, got {:?}",
                resolved.map(|(target, _)| target)
            );
        }
    }

    /// RULE: the driver hands the output to the task's log router, so a task definition holding
    /// none routes nowhere — and the router is the container carrying a
    /// `firelensConfiguration`.
    #[test]
    fn the_router_is_the_container_configured_as_one() {
        let plain = ContainerDefinition {
            name: Some("app".to_string()),
            ..ContainerDefinition::default()
        };
        let configured = ContainerDefinition {
            name: Some("router".to_string()),
            firelens_configuration: Some(router(&[])),
            ..ContainerDefinition::default()
        };
        let cases: [(&str, Vec<ContainerDefinition>, bool); 2] = [
            ("no container is a log router", vec![plain.clone()], false),
            (
                "one container carries a firelensConfiguration",
                vec![plain, configured],
                true,
            ),
        ];
        for (case, containers, routes) in cases {
            let found = task_log_router(&containers);
            assert_eq!(
                found.is_some(),
                routes,
                "case {case:?}: expected a log router present={routes}, got {found:?}"
            );
            let resolved = routed_delivery(
                Some(&routed(&[(OPTION_LOG_STREAM_NAME, "stream")])),
                found,
                &container(),
                "us-west-2",
            );
            assert_eq!(
                resolved.is_some(),
                routes,
                "case {case:?}: expected a delivery present={routes}, got {:?}",
                resolved.map(|(target, _)| target)
            );
        }
    }
}
