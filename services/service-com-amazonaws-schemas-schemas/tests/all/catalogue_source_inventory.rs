// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the INVENTORY of event sources the AWS-managed
//! `aws.events` catalogue publishes.
//!
//! The rule under test: the service-owned catalogue publishes an entry for every event
//! source AWS publishes events for — its own event types, plus the CloudTrail-delivered
//! family where that source carries it — so a client paging the registry reads every
//! published name, and the entries of two sources follow one another in the order the
//! registry collates names in rather than one source's entries standing where another's
//! belong. A source the catalogue does not hold is not merely one absent schema: it
//! moves every later entry of the walk onto an offset that is not its own.
//!
//! The rows below are the sources whose entries the published catalogue carries and the
//! event types it publishes for each of them, read off the catalogue one source at a
//! time; which event types a source publishes is per-source data, not a template over
//! sources.
//!
//! Every case drives the real wire path, through the harness in
//! `registry_schema_lifecycle.rs` — nothing here touches the state struct directly.

use serde_json::json;
use service_com_amazonaws_schemas_schemas::state::{
    AWS_MANAGED_REGISTRY, CLOUD_TRAIL_EVENT_FAMILY, CLOUD_TRAIL_EVENT_NAME,
    LEGACY_CLOUD_TRAIL_EVENT_NAME, MAX_PAGE_SIZE,
};

use crate::registry_schema_lifecycle::{
    in_collated_order, listed_versions, published_summary, schema_names, schema_uri, versions_uri,
    walk, Emulator,
};

/// The listing of the AWS-managed registry's schemas.
fn catalogue_uri() -> String {
    format!("/v1/registries/name/{AWS_MANAGED_REGISTRY}/schemas")
}

/// The listing of the catalogue's entries published for one event source.
fn source_listing_uri(source: &str) -> String {
    format!("{}?schemaNamePrefix={source}@", catalogue_uri())
}

/// What the catalogue publishes for one event source.
struct SourceRow {
    source: &'static str,
    /// The event types published for it as `<EventName>`, beside the
    /// CloudTrail-delivered family where it carries that family.
    own: &'static [&'static str],
    /// Whether the catalogue publishes the whole CloudTrail-delivered family for it.
    cloud_trail_family: bool,
}

/// The rows the inventory cases run over.
///
/// Source: the published `aws.events` catalogue, one source at a time (the names a walk
/// of the registry reads back). They differ along what the rule generalises over: a
/// source carrying the CloudTrail-delivered family alone, one carrying that family
/// beside an event type of its own, sources publishing only their own event types (ten
/// of them, seven, five, two and one), sources carrying that family beside a whole
/// family of their own (seventeen event types, six, four, three and two), a source whose
/// namespace is a prefix of another source's namespace, event names that run their words
/// together, and event names that carry a hyphen from their `detail-type`.
fn source_rows() -> Vec<SourceRow> {
    vec![
        SourceRow {
            source: "aws.b2bi",
            own: &["AcknowledgementCompleted"],
            cloud_trail_family: true,
        },
        SourceRow {
            source: "aws.chime-sdk-media-pipelines",
            own: &[],
            cloud_trail_family: true,
        },
        SourceRow {
            source: "aws.chime-sdk-voice",
            own: &[],
            cloud_trail_family: true,
        },
        SourceRow {
            source: "aws.ec2fleet",
            own: &[
                "EC2FleetError",
                "EC2FleetInformation",
                "EC2FleetInstanceChange",
                "EC2FleetSpotInstanceRequestChange",
                "EC2FleetStateChange",
                "EC2SpotFleetError",
                "EC2SpotFleetInformation",
                "EC2SpotFleetInstanceChange",
                "EC2SpotFleetSpotInstanceRequestChange",
                "EC2SpotFleetStateChange",
            ],
            cloud_trail_family: false,
        },
        SourceRow {
            source: "aws.epfs",
            own: &[
                "NodeIdentificationJobStateChanged",
                "PowerFlowJobStateChanged",
                "PowerFlowNodeJobStateChanged",
                "SessionStateChanged",
                "SubsystemAnalysisJobStateChanged",
            ],
            cloud_trail_family: false,
        },
        SourceRow {
            source: "aws.factstore",
            own: &["NewCommitPushed"],
            cloud_trail_family: false,
        },
        SourceRow {
            source: "aws.finspace-api",
            own: &[],
            cloud_trail_family: true,
        },
        SourceRow {
            source: "aws.glue-autodebug",
            own: &[
                "AutoVersionJobStateChange",
                "AutodebugmetadatakeysharedfromOrca",
                "Autoversionjobruncompleted",
                "Autoversionjobversionupdated",
                "DataQualityEvaluationResultsAvailable",
                "DataQualityTaskStateChange",
                "EntityMeteringEvent",
            ],
            cloud_trail_family: false,
        },
        SourceRow {
            source: "aws.goshawk",
            own: &[
                "CodeArtifactPackageVersionStateChange",
                "GoshawkRepositoryStateChange",
            ],
            cloud_trail_family: false,
        },
        SourceRow {
            source: "aws.health-agent",
            own: &[],
            cloud_trail_family: true,
        },
        SourceRow {
            source: "aws.health",
            own: &["AWSHealthAbuseEvent", "AWSHealthEvent"],
            cloud_trail_family: true,
        },
        SourceRow {
            source: "aws.inspector-scan",
            own: &[],
            cloud_trail_family: true,
        },
        SourceRow {
            source: "aws.iotsecuredtunneling",
            own: &[],
            cloud_trail_family: true,
        },
        SourceRow {
            source: "aws.dms",
            own: &[
                "DMSDataMigrationStateChange",
                "DMSReplicationEndpointStateChange",
                "DMSReplicationInstanceStateChange",
                "DMSReplicationTaskStateChange",
            ],
            cloud_trail_family: true,
        },
        SourceRow {
            source: "aws.ds",
            own: &["DirectoryServiceDomainControllerDiscoveryUpdate"],
            cloud_trail_family: true,
        },
        SourceRow {
            source: "aws.ec2spotfleet",
            own: &[
                "EC2FleetError",
                "EC2FleetInformation",
                "EC2FleetInstanceChange",
                "EC2FleetSpotInstanceRequestChange",
                "EC2FleetStateChange",
                "EC2SpotFleetError",
                "EC2SpotFleetInformation",
                "EC2SpotFleetInstanceChange",
                "EC2SpotFleetSpotInstanceRequestChange",
                "EC2SpotFleetStateChange",
            ],
            cloud_trail_family: false,
        },
        SourceRow {
            source: "aws.gamelift",
            own: &[
                "GameLiftFleetEvent",
                "GameLiftMatchmakingEvent",
                "GameLiftQueuePlacementEvent",
            ],
            cloud_trail_family: true,
        },
        SourceRow {
            source: "aws.ivs",
            own: &[
                "IVSAdBreakStateChange",
                "IVSChannelAgentSessionStateChange",
                "IVSLimitBreach",
                "IVSRecordingStateChange",
                "IVSStageUpdate",
                "IVSStreamStateChange",
            ],
            cloud_trail_family: true,
        },
        SourceRow {
            source: "aws.kafka-cluster",
            own: &[],
            cloud_trail_family: true,
        },
        SourceRow {
            source: "aws.oam",
            own: &["AttachedLinkCreated"],
            cloud_trail_family: true,
        },
        SourceRow {
            source: "aws.ses",
            own: &[
                "AdvisorRecommendationStatusOpen",
                "AdvisorRecommendationStatusResolved",
            ],
            cloud_trail_family: true,
        },
        SourceRow {
            source: "aws.social-messaging",
            own: &[
                "WhatsAppCallAccepted",
                "WhatsAppCallConnect",
                "WhatsAppCallFailed",
                "WhatsAppCallHandoverFailed",
                "WhatsAppCallHandoverSucceeded",
                "WhatsAppCallRejected",
                "WhatsAppCallRinging",
                "WhatsAppCallTerminate",
                "WhatsAppMessageDelivered",
                "WhatsAppMessageFailed",
                "WhatsAppMessageHandoverFailed",
                "WhatsAppMessageHandoverSucceeded",
                "WhatsAppMessageRead",
                "WhatsAppMessageReceived",
                "WhatsAppMessageSent",
            ],
            cloud_trail_family: false,
        },
        SourceRow {
            source: "aws.ssm",
            own: &[
                "ApproverAccessRequestStatusUpdate",
                "CalendarStateChange",
                "ConfigurationComplianceStateChange",
                "EC2AutomationExecutionStatus-changeNotification",
                "EC2AutomationStepStatus-changeNotification",
                "EC2CommandInvocationStatus-changeNotification",
                "EC2CommandStatus-changeNotification",
                "EC2StateManagerAssociationStateChange",
                "EC2StateManagerInstanceAssociationStateChange",
                "InventoryResourceStateChange",
                "MaintenanceWindowExecutionState-changeNotification",
                "MaintenanceWindowState-changeNotification",
                "MaintenanceWindowTargetRegistrationNotification",
                "MaintenanceWindowTaskExecutionState-changeNotification",
                "MaintenanceWindowTaskTargetInvocationState-changeNotification",
                "ParameterStoreChange",
                "ParameterStorePolicyAction",
            ],
            cloud_trail_family: true,
        },
    ]
}

/// Every `<source>@<EventName>` the catalogue publishes for one row, in the order a
/// listing serves them: one source's entries share the source part of their names, so
/// the event names decide the order (the rule `schema_name_collation.rs` owns).
fn published_names(row: &SourceRow) -> Vec<String> {
    let mut names: Vec<String> = row
        .own
        .iter()
        .map(|event| format!("{}@{event}", row.source))
        .collect();
    if row.cloud_trail_family {
        names.extend(
            CLOUD_TRAIL_EVENT_FAMILY
                .iter()
                .map(|(_, event)| format!("{}@{event}", row.source)),
        );
    }
    names.sort();
    names
}

/// RULE: the catalogue publishes an entry for every event source AWS publishes events
/// for — exactly the event types held for that source, and the CloudTrail-delivered
/// family where the source carries it — and every listed name stands behind a readable
/// schema rather than a name nothing backs.
#[tokio::test]
async fn the_catalogue_publishes_every_event_source_it_holds_entries_for() {
    let emulator = Emulator::new();

    for row in source_rows() {
        let listed = walk(&emulator, &source_listing_uri(row.source), None, schema_names).await;
        assert_eq!(
            listed,
            published_names(&row),
            "case {:?}: the catalogue must publish exactly the event types held for it, \
             got {listed:?}",
            row.source
        );

        for name in &listed {
            let described = emulator
                .call("GET", &schema_uri(AWS_MANAGED_REGISTRY, name), None)
                .await;
            assert_eq!(
                described.status, 200,
                "case {name:?}: expected 200 from DescribeSchema, got {} {:?}",
                described.status, described.body
            );
            assert_eq!(
                described.str_at("SchemaName"),
                *name,
                "case {name:?}: the read answers the schema the listing named"
            );
        }
    }
}

/// RULE (an invariant): because the catalogue holds every published source, a walk of
/// the registry puts each source's entries at the offset its membership implies — every
/// entry of a source that collates earlier precedes every entry of the next source, so
/// no source's entries stand where another's belong, whatever page size the walk asks
/// for.
#[tokio::test]
async fn one_source_block_follows_another_at_the_offset_membership_implies() {
    let emulator = Emulator::new();

    // Rows: pairs of namespaces that collate next to one another, where one is a prefix
    // of the other (`aws.health@` before `aws.health-agent@`, because the separator ends
    // a source name before any character a longer one carries there) and where they
    // merely share a stem. Each pair is a place the walk would skew if the earlier
    // source were missing.
    let neighbours = [
        ("aws.b2bi@", "aws.backup@"),
        ("aws.chime@", "aws.chime-sdk-media-pipelines@"),
        ("aws.chime-sdk-media-pipelines@", "aws.chime-sdk-voice@"),
        ("aws.dms@", "aws.drs@"),
        ("aws.ds@", "aws.dynamodb@"),
        ("aws.ec2fleet@", "aws.ec2spotfleet@"),
        ("aws.ec2spotfleet@", "aws.ecr@"),
        ("aws.epfs@", "aws.es@"),
        ("aws.factstore@", "aws.finspace@"),
        ("aws.finspace@", "aws.finspace-api@"),
        ("aws.gamelift@", "aws.glacier@"),
        ("aws.glue@", "aws.glue-autodebug@"),
        ("aws.goshawk@", "aws.grafana@"),
        ("aws.health@", "aws.health-agent@"),
        ("aws.inspector-scan@", "aws.inspector2@"),
        ("aws.iotsecuredtunneling@", "aws.iotsitewise@"),
        ("aws.ivs@", "aws.kafka@"),
        ("aws.kafka@", "aws.kafka-cluster@"),
        ("aws.oam@", "aws.opensearch@"),
        ("aws.ses@", "aws.shield@"),
        ("aws.sns@", "aws.social-messaging@"),
        ("aws.social-messaging@", "aws.sqs@"),
        ("aws.ssm@", "aws.ssm-contacts@"),
    ];

    // Page sizes: the default, a size the catalogue is no multiple of, and the largest
    // page the service serves. The offsets a walk reads must not depend on it.
    for limit in [None, Some(64), Some(MAX_PAGE_SIZE)] {
        let walked = walk(&emulator, &catalogue_uri(), limit, schema_names).await;
        assert_eq!(
            walked,
            in_collated_order(walked.clone()),
            "case limit={limit:?}: a walk reads the catalogue in the order it collates \
             names in"
        );

        for (earlier, later) in neighbours {
            let first = walked.iter().position(|name| name.starts_with(earlier));
            let last = walked.iter().rposition(|name| name.starts_with(earlier));
            let next = walked.iter().position(|name| name.starts_with(later));
            assert!(
                first.is_some() && last.is_some() && next.is_some(),
                "case limit={limit:?} {earlier:?} before {later:?}: both sources must be \
                 published, got first={first:?} last={last:?} next={next:?}"
            );
            let (Some(first), Some(last), Some(next)) = (first, last, next) else {
                continue;
            };
            assert!(
                last < next,
                "case limit={limit:?} {earlier:?} before {later:?}: every entry of the \
                 earlier source precedes the later source's, got {first}..={last} and \
                 {next}"
            );
            // The earlier source's entries are one contiguous block, so the offset of
            // everything after it is shifted by exactly its membership.
            let block = &walked[first..=last];
            assert!(
                block.iter().all(|name| name.starts_with(earlier)),
                "case limit={limit:?} {earlier:?}: a source's entries are contiguous, \
                 got {block:?}"
            );
        }
    }
}

/// One entry of a newly published source and what the catalogue publishes for it.
struct EntryRow {
    schema: &'static str,
    /// The number of versions the catalogue publishes for it.
    version_count: u64,
    /// The publication instant it reports, where the catalogue publishes one of its
    /// own.
    published: Option<&'static str>,
}

/// How many versions of the schema named `schema` the store holds, read back through the
/// listing that serves them (the harness's one reducer over that listing).
async fn versions_held(emulator: &Emulator, schema: &str) -> usize {
    let versions = emulator
        .call("GET", &versions_uri(AWS_MANAGED_REGISTRY, schema), None)
        .await;
    listed_versions(&versions).len()
}

/// RULE: `ListSchemas` reports each entry's own published `VersionCount` — and every
/// version it claims is readable — and, for an entry the catalogue publishes a
/// publication instant for, that instant rather than one derived from the entry's name.
#[tokio::test]
async fn a_published_entry_of_a_new_source_reports_its_own_count_and_instant() {
    let emulator = Emulator::new();

    // Rows: counts 1, 2 and 4; entries with a published instant and entries with none;
    // one entry of a source that also carries the CloudTrail-delivered family and one
    // of a source that carries only its own event types.
    let rows = [
        EntryRow {
            schema: "aws.b2bi@AcknowledgementCompleted",
            version_count: 2,
            published: None,
        },
        EntryRow {
            schema: "aws.b2bi@AWSAPICallviaCloudTrail",
            version_count: 1,
            published: None,
        },
        EntryRow {
            schema: "aws.health@AWSHealthAbuseEvent",
            version_count: 4,
            published: Some("2026-03-12T21:12:29Z"),
        },
        EntryRow {
            schema: "aws.ec2fleet@EC2FleetStateChange",
            version_count: 1,
            published: Some("2020-12-17T18:43:39Z"),
        },
        EntryRow {
            schema: "aws.goshawk@GoshawkRepositoryStateChange",
            version_count: 1,
            published: None,
        },
    ];

    for row in rows {
        let summary = published_summary(&emulator, AWS_MANAGED_REGISTRY, row.schema).await;
        assert_eq!(
            summary["VersionCount"],
            json!(row.version_count),
            "case {:?}: the summary must report the published version count, got \
             {summary:?}",
            row.schema
        );
        if let Some(published) = row.published {
            assert_eq!(
                summary["LastModified"],
                json!(published),
                "case {:?}: the summary must report the published instant, got {summary:?}",
                row.schema
            );
        }

        let versions = versions_held(&emulator, row.schema).await;
        assert_eq!(
            u64::try_from(versions).unwrap_or(u64::MAX),
            row.version_count,
            "case {:?}: the store must hold every version the count claims",
            row.schema
        );
    }
}

/// RULE: a summary of a catalogue entry carries the members `SchemaSummary` models for a
/// published schema — the `<source>@<EventName>` name, the number of versions the store
/// actually holds for it, the (empty) tag set of a schema no caller tagged and the
/// instant the read of that same schema reports — whichever source published it, so an
/// entry of one source is reported exactly as an entry of any other.
///
/// Driven over the FIRST entry of each source the inventory above names, selected by its
/// own name so the case does not depend on which page it lands on. Nothing here is
/// compared against a constant this suite carries: the count is checked against the
/// versions `ListSchemaVersions` serves and the instant against the one
/// `DescribeSchema` serves, so a summary composed from anything but the stored schema
/// fails the case.
#[tokio::test]
async fn a_summary_reports_the_modelled_members_of_every_published_source() {
    let emulator = Emulator::new();

    for row in source_rows() {
        let names = published_names(&row);
        let schema = names
            .first()
            .unwrap_or_else(|| panic!("case {:?}: the row publishes no entry", row.source))
            .clone();
        let summary = published_summary(&emulator, AWS_MANAGED_REGISTRY, &schema).await;
        assert_eq!(
            summary["tags"],
            json!({}),
            "case {schema:?}: a schema no caller tagged reports an empty tag set, got \
             {summary:?}"
        );

        // The count the summary reports is the number of versions the store holds for
        // that schema, read back through the listing that serves them.
        let held = versions_held(&emulator, &schema).await;
        assert_eq!(
            summary["VersionCount"],
            json!(held),
            "case {schema:?}: the summary counts the versions the store holds ({held}), \
             got {summary:?}"
        );

        // And the instant it reports is the one the read of that same schema reports:
        // two reads of one published entry cannot disagree about when it was published.
        let described = emulator
            .call("GET", &schema_uri(AWS_MANAGED_REGISTRY, &schema), None)
            .await;
        assert_eq!(
            described.status, 200,
            "case {schema:?}: expected 200 from DescribeSchema, got {} {:?}",
            described.status, described.body
        );
        assert_eq!(
            summary["LastModified"], described.body["LastModified"],
            "case {schema:?}: the summary reports the instant the read reports, got \
             {summary:?} and {:?}",
            described.body
        );
        assert!(
            summary["LastModified"]
                .as_str()
                .is_some_and(|instant| instant.contains('T') && instant.ends_with('Z')),
            "case {schema:?}: the instant is a date-time, got {summary:?}"
        );
    }
}

/// What the catalogue publishes for one event source, as the membership cases below read
/// it back: the event types of its own, whether it carries the CloudTrail-delivered
/// family at all, and whether it carries the legacy spelling of the API-call event
/// beside the current one.
struct MembershipRow {
    source: &'static str,
    /// The event types published for it as `<EventName>`, apart from the
    /// CloudTrail-delivered family and the legacy API-call spelling below.
    own: &'static [&'static str],
    cloud_trail_family: bool,
    legacy_api_call: bool,
    /// The entry at this offset of the source's block, where the recorded page pins one:
    /// `(offset, <EventName>)`.
    pinned: Option<(usize, &'static str)>,
}

/// The rows the membership cases run over.
///
/// Source: the recorded pages of the published `aws.events` catalogue, one source at a
/// time (fixture `schemas-catalog-list-schemas`). They differ along what the rule
/// generalises over: a source the catalogue publishes an event type of its own and NO
/// CloudTrail-delivered family for, a second such source publishing nothing else at all,
/// six sources the catalogue publishes that family alone for, two sources that carry the
/// family while publishing only ONE spelling of the API-call event, and two that carry
/// the family, a second spelling of the API-call event and event types of their own —
/// with the offset the recorded page reports an entry at inside its source's block.
fn membership_rows() -> Vec<MembershipRow> {
    vec![
        MembershipRow {
            source: "aws.application-autoscaling",
            own: &["ApplicationAutoScalingScalingActivityStateChange"],
            cloud_trail_family: false,
            legacy_api_call: false,
            pinned: Some((0, "ApplicationAutoScalingScalingActivityStateChange")),
        },
        MembershipRow {
            source: "aws.moontide",
            own: &["DevelopmentEnvironmentStateChange"],
            cloud_trail_family: false,
            legacy_api_call: false,
            pinned: None,
        },
        MembershipRow {
            source: "aws.moonsail",
            own: &[],
            cloud_trail_family: true,
            legacy_api_call: false,
            pinned: Some((0, CLOUD_TRAIL_EVENT_NAME)),
        },
        MembershipRow {
            source: "aws.qapps",
            own: &[],
            cloud_trail_family: true,
            legacy_api_call: false,
            pinned: Some((0, CLOUD_TRAIL_EVENT_NAME)),
        },
        MembershipRow {
            source: "aws.qbusiness",
            own: &[],
            cloud_trail_family: true,
            legacy_api_call: false,
            pinned: None,
        },
        MembershipRow {
            source: "aws.route53-recovery-control-config",
            own: &[],
            cloud_trail_family: true,
            legacy_api_call: false,
            pinned: Some((0, CLOUD_TRAIL_EVENT_NAME)),
        },
        MembershipRow {
            source: "aws.sagemaker-geospatial",
            own: &[],
            cloud_trail_family: true,
            legacy_api_call: false,
            pinned: Some((0, CLOUD_TRAIL_EVENT_NAME)),
        },
        MembershipRow {
            source: "aws.securityagent",
            own: &[],
            cloud_trail_family: true,
            legacy_api_call: false,
            pinned: Some((0, CLOUD_TRAIL_EVENT_NAME)),
        },
        MembershipRow {
            source: "aws.autoscaling",
            own: &["EC2InstanceLaunchSuccessful"],
            cloud_trail_family: true,
            legacy_api_call: true,
            pinned: Some((0, LEGACY_CLOUD_TRAIL_EVENT_NAME)),
        },
        MembershipRow {
            source: "aws.sagemaker",
            own: &[],
            cloud_trail_family: true,
            legacy_api_call: false,
            pinned: Some((0, CLOUD_TRAIL_EVENT_NAME)),
        },
        MembershipRow {
            source: "aws.ec2",
            own: &["CapacityBlockDelivered", "EC2InstanceStateChangeNotification"],
            cloud_trail_family: true,
            legacy_api_call: true,
            pinned: Some((7, "CapacityBlockDelivered")),
        },
        MembershipRow {
            source: "aws.ecs",
            own: &[
                "ECSContainerInstanceHealthChange",
                "ECSTaskStateChange",
            ],
            cloud_trail_family: true,
            legacy_api_call: true,
            pinned: Some((7, "ECSContainerInstanceHealthChange")),
        },
    ]
}

/// Every `<source>@<EventName>` the catalogue publishes for one row, in the order a
/// listing serves them: one source's entries share the source part of their names, so
/// the event names decide the order.
fn published_membership(row: &MembershipRow) -> Vec<String> {
    let mut names: Vec<String> = row
        .own
        .iter()
        .map(|event| format!("{}@{event}", row.source))
        .collect();
    if row.cloud_trail_family {
        names.extend(
            CLOUD_TRAIL_EVENT_FAMILY
                .iter()
                .map(|(_, event)| format!("{}@{event}", row.source)),
        );
    }
    if row.legacy_api_call {
        names.push(format!("{}@{LEGACY_CLOUD_TRAIL_EVENT_NAME}", row.source));
    }
    names.sort();
    names
}

/// RULE: the catalogue's membership is PER SOURCE published data — a source's block is
/// exactly the entries the catalogue publishes for it, so the CloudTrail-delivered family
/// appears only under the sources that carry it, no name is published twice under two
/// spellings unless the catalogue publishes both, and a name the catalogue does not
/// publish resolves to nothing.
#[tokio::test]
async fn a_source_publishes_neither_more_nor_fewer_rows_than_the_catalogue_holds() {
    let emulator = Emulator::new();

    for row in membership_rows() {
        let expected = published_membership(&row);
        let listed = walk(&emulator, &source_listing_uri(row.source), None, schema_names).await;
        assert_eq!(
            listed, expected,
            "case {:?}: the catalogue must publish exactly the entries held for it, got \
             {listed:?}",
            row.source
        );

        // The offset the recorded page reports an entry at inside the source's block:
        // a row the source does not publish, or one it publishes twice, moves it.
        if let Some((offset, event)) = row.pinned {
            let at = listed.get(offset);
            assert_eq!(
                at.map(String::as_str),
                Some(format!("{}@{event}", row.source).as_str()),
                "case {:?}: the block must carry {event:?} at offset {offset}, got \
                 {at:?} in {listed:?}",
                row.source
            );
        }

        // Every published name stands behind a readable schema, and a spelling the
        // catalogue does not publish for this source resolves to nothing rather than
        // standing in for the one it does.
        for name in &listed {
            let described = emulator
                .call("GET", &schema_uri(AWS_MANAGED_REGISTRY, name), None)
                .await;
            assert_eq!(
                described.status, 200,
                "case {name:?}: expected 200 from DescribeSchema, got {} {:?}",
                described.status, described.body
            );
        }
        if !row.legacy_api_call {
            let absent = format!("{}@{LEGACY_CLOUD_TRAIL_EVENT_NAME}", row.source);
            let described = emulator
                .call("GET", &schema_uri(AWS_MANAGED_REGISTRY, &absent), None)
                .await;
            assert_eq!(
                described.status, 404,
                "case {absent:?}: the catalogue publishes no such entry, got {} {:?}",
                described.status, described.body
            );
        }
        if !row.cloud_trail_family {
            let absent = format!("{}@{CLOUD_TRAIL_EVENT_NAME}", row.source);
            let described = emulator
                .call("GET", &schema_uri(AWS_MANAGED_REGISTRY, &absent), None)
                .await;
            assert_eq!(
                described.status, 404,
                "case {absent:?}: the catalogue publishes no CloudTrail-delivered row \
                 for this source, got {} {:?}",
                described.status, described.body
            );
        }
    }
}

/// RULE (the same membership read as an invariant of the WALK): because each source's
/// block holds exactly its published entries, the block of a source that collates
/// earlier ends before the next source's begins, at every page size — so neither a row
/// the catalogue does not publish nor a source it does publish shifts a later page onto
/// an offset that is not its own.
#[tokio::test]
async fn a_newly_held_sources_block_does_not_displace_the_next_source() {
    let emulator = Emulator::new();

    // Pairs of namespaces that collate next to one another, each the place a walk would
    // skew if the earlier source were absent from the catalogue or carried rows the
    // catalogue does not publish for it. WHICH of a pair collates first is the rule
    // `schema_name_collation.rs` owns (the source part of the name decides, so a source
    // whose namespace extends another's follows it); what the recorded pages establish
    // is that both sources are published and that one source's block does not reach into
    // the other's.
    let neighbours = [
        ("aws.application-autoscaling@", "aws.application-insights@"),
        ("aws.moonsail@", "aws.moontide@"),
        ("aws.moontide@", "aws.mq@"),
        ("aws.qapps@", "aws.qbusiness@"),
        ("aws.qbusiness@", "aws.qldb@"),
        ("aws.route53@", "aws.route53-recovery-control-config@"),
        ("aws.sagemaker@", "aws.sagemaker-geospatial@"),
        ("aws.securityagent@", "aws.securityhub@"),
    ];

    for limit in [None, Some(64), Some(MAX_PAGE_SIZE)] {
        let walked = walk(&emulator, &catalogue_uri(), limit, schema_names).await;

        for (earlier, later) in neighbours {
            let first = walked.iter().position(|name| name.starts_with(earlier));
            let last = walked.iter().rposition(|name| name.starts_with(earlier));
            let next = walked.iter().position(|name| name.starts_with(later));
            let (Some(first), Some(last), Some(next)) = (first, last, next) else {
                panic!(
                    "case limit={limit:?} {earlier:?} before {later:?}: both sources must \
                     be published, got first={first:?} last={last:?} next={next:?}"
                );
            };
            assert!(
                last < next,
                "case limit={limit:?} {earlier:?} before {later:?}: every entry of the \
                 earlier source precedes the later source's, got {first}..={last} and \
                 {next}"
            );
            let block = &walked[first..=last];
            assert!(
                block.iter().all(|name| name.starts_with(earlier)),
                "case limit={limit:?} {earlier:?}: a source's entries are contiguous, got \
                 {block:?}"
            );
        }
    }
}
