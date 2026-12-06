// SPDX-License-Identifier: CC0-1.0

//! The elements the shared `rds` Query front door publishes on a record it answers with —
//! one of its engine-version and orderable-option catalogs, one DB instance or one DB
//! cluster — that no view's model declares a member for.
//!
//! # The gap this closes
//!
//! Amazon RDS, Amazon DocumentDB and Amazon Neptune are views of ONE Query front door, and
//! that door answers `DescribeDBEngineVersions` and `DescribeOrderableDBInstanceOptions`
//! from its own internal record shape rather than from the published model of the view a
//! client addressed: the recorded wire of a catalog read carries `MinorEngineVersion`,
//! `SupportsRDSProxy` and `SupportsCluster` on EVERY engine-version record — and
//! `SupportsEnhancedBinlog` and `SupportsChangeDataCaptureStreams` beside them on a record of
//! an engine whose storage a CLUSTER manages — `MajorEngineVersion` and `MinorEngineVersion`
//! on each upgrade target of a record of the two engines whose own control plane publishes the
//! line a release belongs to, with `SupportsSnapshotUpgrade` beside them and
//! `SupportsGlobalMinorVersionUpgrade` on the graph engine's, and
//! `SupportsOptimizedReads`, `SupportsOptimizedWrites` and `RequiresCustomProcessorFeatures`
//! on every orderable option — elements
//! `smithy_query(query="shape",shape="DBEngineVersion,UpgradeTarget,OrderableDBInstanceOption")`
//! finds in NONE of the three models. A client that branches on one of them reads absence
//! where the door answers an explicit value, and cannot tell "this engine does not offer
//! it" from "the service did not answer".
//!
//! The same gap is open on the door's DB CLUSTER record, which the recorded wire renders
//! `DocdbAnalyticsEnabled` and `DBActivityStreamStatus` on, and on its DB CLUSTER SNAPSHOT
//! record, which carries `FullSnapshotSizeInBytes` — three more names
//! `smithy_query(query="shape",shape="DBCluster,DBClusterSnapshot")` finds in none of the
//! three models:
//!
//! * the analytics flag says whether the cluster runs the analytics engine of the document
//!   control plane, which no create or modify of this door offers a member to enable — so it
//!   reports off on every cluster this door answers with
//!   ([`CLUSTER_DOCDB_ANALYTICS_ENABLED`]), the same way the instance element below does;
//! * the activity-stream element reports the state of the cluster's DATABASE ACTIVITY STREAM,
//!   which the record already states under the one name a model declares
//!   (`DBCluster$ActivityStreamStatus`, `stopped` for a cluster no stream was ever started
//!   on), so it is read off the record rather than answered a second time;
//! * the snapshot element reports the full size of the data the snapshot holds, which the
//!   service that took it measured when the copy was taken and keeps on its own record of it
//!   — a number no response member carries, so it is read through [`DoorRecordState`].
//!
//! The same gap is open on the door's DB INSTANCE record, which the recorded wire renders
//! `HttpEndpointEnabled` on — a name
//! `smithy_query(query="shape",shape="DBInstance")` finds in none of the three models
//! either. It reports the RDS Data API HTTP endpoint, and that endpoint is a DB CLUSTER's:
//! `DBCluster` carries the only modelled member for the flag, `CreateDBCluster` and
//! `ModifyDBCluster` carry the only `EnableHttpEndpoint` input, and `EnableHttpEndpoint` /
//! `DisableHttpEndpoint` address a cluster by `ResourceArn` ("The Amazon Resource Name (ARN)
//! of the DB cluster"). No input or operation of a DB instance enables one, so an instance
//! has no HTTP endpoint of its own and the element the door publishes on an instance record
//! reports it off ([`INSTANCE_HTTP_ENDPOINT_ENABLED`]) — a definite value, where absence
//! leaves a client that gates a Data API call on the flag unable to tell "not enabled" from
//! "not answered".
//!
//! The same gap is open on the door's DB CLUSTER record. The recorded wire renders
//! `DocdbAnalyticsEnabled` and `CustomDataGroupPresent` on EVERY cluster record this door
//! answers with, and `DBActivityStreamStatus` on the record a cluster READ answers with —
//! the read reports the stream state the stored cluster carries, where a call that CHANGES a
//! cluster answers from the record it has just written and renders no state for it.
//! `smithy_query(query="shape",shape="DBCluster")` finds none of the three names on the
//! cluster record of a document or graph view. Analytics is turned on by no input and no
//! operation of this door, and a data group is one of the "data groups that you created"
//! (`DBCluster$CustomDataGroupPresent`, the one view whose model declares a member for it),
//! which a cluster of a view serving no operation that creates one holds none of — so both
//! report off ([`CLUSTER_DOCDB_ANALYTICS_ENABLED`], [`CLUSTER_CUSTOM_DATA_GROUP_PRESENT`]).
//! The stream state is the CLUSTER's own: the state the record itself reports where the
//! view's model declares a member for it, and [`ACTIVITY_STREAM_STOPPED`] for a cluster on
//! which no database activity stream was ever started.
//!
//! An element is published only where the record did not already write a member of that
//! NAME: a view whose model does declare one keeps its own projection, so no record carries
//! one name twice.
//!
//! For an engine whose own control plane publishes a capability catalog, every one of those
//! elements is an engine-fixed fact that catalog already holds
//! ([`crate::docdb_engine_catalog`]) — the capability sets that catalog publishes are what
//! the projections of both views report the modelled half of — so the values are READ from
//! that one catalog here rather than restated. For an engine this door answers from its own
//! tables, each element is the capability's own PUBLISHED SCOPE, answered for the engine, the
//! release and the instance class the record itself names ([`offers_rds_proxy`],
//! [`is_deployed_as_a_cluster`], [`offers_enhanced_binlog`], [`offers_optimized_reads`],
//! [`offers_optimized_writes`], [`REQUIRES_CUSTOM_PROCESSOR_FEATURES`]) — never from the
//! request that asked for the record, and never per operation.
//!
//! A version comparison is the shared one every version-scoped capability of this front door
//! is answered with ([`crate::rds_cluster_parameters::engine_version_precedes`]), never a
//! string comparison: `8.0.9` does not precede `8.0.30` the way its text would.
//!
//! A member no model declares has no generated field to carry it, and the models in
//! `smithy-model/` are the vendored contract, so this closes the gap at the typed
//! [`Operation`] seam instead — exactly as [`crate::query_decimal_floats`] closes the
//! floating-point rendering gap, and in the same shape: the wrapped operation's output is
//! serialized with each record above carrying the elements this door publishes on it, and
//! nothing else about
//! the walk changes. Every modelled element keeps its name, its order and its schema, and a
//! record of an engine whose control plane publishes no such catalog is untouched.
//!
//! # How a service serves its operations through it
//!
//! From its routing table, where its operations are constructed, as with any other wrapper
//! of this crate:
//!
//! ```ignore
//! table.serve_behind(
//!     crate::ops::describe_db_engine_versions::DescribeDBEngineVersions::new(engine),
//!     CallKind::Reporting,
//!     CatalogElementsOperation::new,
//! );
//! ```
//!
//! The wrapper runs the framework's own deserialize -> validate -> handle -> serialize
//! sequence ([`smithy_server_runtime::run_operation_http`]) and forwards the wrapped
//! operation's modelled auth schemes, so no status, code or message is this module's. A
//! service that reaches its output as a `&dyn SerializableStruct` instead wraps it with
//! [`CatalogElementsRef`].
//!
//! One element is not on the record the response carries — the full size of a snapshot's data,
//! which the service measured when the copy was taken — so a service whose records carry it
//! passes a reader of its own store beside the operation
//! ([`CatalogElementsOperation::with_state`], [`DoorRecordState`]).
//!
//! # What is NOT published here
//!
//! A member a view's model DOES declare stays with the handler that projects the record, and
//! the elements the wire renders on the UPGRADE TARGETS of an engine whose release numbering
//! does not state the LINE a release belongs to are not written: a target carries no
//! `MajorEngineVersion` of its own to read the line off, this door's own engines each number
//! their releases their own way, and no recorded answer for their targets has been read back —
//! so the report that carries them is the one that owns the question. The seam for them is
//! this one, keyed on their own record ([`DoorRecord::UpgradeTarget`]).

use std::sync::Arc;

use aws_smithy_runtime_api::http::{Request as RtRequest, Response as RtResponse};
use aws_smithy_schema::serde::{SerdeError, SerializableStruct, ShapeSerializer};
use aws_smithy_schema::{Schema, ShapeId, ShapeType};
use aws_smithy_types::{BigDecimal, BigInteger, DateTime, Document};
use smithy_server_runtime::{
    BoxFuture, ErasedOperation, Operation, OperationContext, PreDispatchProtocol, Service,
};

/// The namespace the synthetic member schemas below carry: the front door's own, since the
/// elements are the DOOR's internal projection rather than any one view's model. The XML
/// writer names an element from the member's own name (`xml_element_name` reads
/// `@xmlName`, then the member name), so the namespace is the element's identity and never
/// reaches the wire.
const FRONT_DOOR_NAMESPACE: &str = "com.amazonaws.rds";

/// One element this module writes: a member schema and the value it carries.
enum PublishedElement {
    /// A boolean capability flag.
    Flag(&'static Schema, bool),
    /// A string-valued element (a version component, a resource's state).
    Text(&'static Schema, String),
    /// A count of bytes.
    Size(&'static Schema, i64),
}

impl PublishedElement {
    /// Write this element through the codec's own serializer, as the member it is.
    fn write(&self, serializer: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        match self {
            Self::Flag(schema, value) => serializer.write_boolean(schema, *value),
            Self::Text(schema, value) => serializer.write_string(schema, value),
            Self::Size(schema, value) => serializer.write_long(schema, *value),
        }
    }

    /// The name of the member this element is written as, which is what says whether the
    /// record already carries one.
    fn member_name(&self) -> Option<&'static str> {
        match self {
            Self::Flag(schema, _) | Self::Text(schema, _) | Self::Size(schema, _) => {
                schema.member_name()
            }
        }
    }
}

/// One synthetic member schema: an element of `record` named `member`, of `shape_type`.
///
/// `index` is the member's position among the ones THIS module writes; nothing on the
/// serialize side reads it (the XML writer reads the element name alone), and no
/// deserializer ever sees one of these, because no request carries a response record.
macro_rules! element_schema {
    ($name:ident, $record:literal, $member:literal, $shape_type:expr, $index:literal) => {
        static $name: Schema = Schema::new_member(
            ShapeId::from_static(
                concat!("com.amazonaws.rds#", $record, "$", $member),
                FRONT_DOOR_NAMESPACE,
                $member,
            ),
            $shape_type,
            $member,
            $index,
        );
    };
}

// The engine-version record's own elements.
element_schema!(
    VERSION_MINOR,
    "DBEngineVersion",
    "MinorEngineVersion",
    ShapeType::String,
    0
);
element_schema!(
    VERSION_RDS_PROXY,
    "DBEngineVersion",
    "SupportsRDSProxy",
    ShapeType::Boolean,
    1
);
element_schema!(
    VERSION_CLUSTER,
    "DBEngineVersion",
    "SupportsCluster",
    ShapeType::Boolean,
    2
);
element_schema!(
    VERSION_ENHANCED_BINLOG,
    "DBEngineVersion",
    "SupportsEnhancedBinlog",
    ShapeType::Boolean,
    3
);
element_schema!(
    VERSION_CHANGE_DATA_CAPTURE_STREAMS,
    "DBEngineVersion",
    "SupportsChangeDataCaptureStreams",
    ShapeType::Boolean,
    4
);

// One upgrade target of such a record.
element_schema!(
    TARGET_MAJOR,
    "UpgradeTarget",
    "MajorEngineVersion",
    ShapeType::String,
    0
);
element_schema!(
    TARGET_MINOR,
    "UpgradeTarget",
    "MinorEngineVersion",
    ShapeType::String,
    1
);
element_schema!(
    TARGET_SNAPSHOT_UPGRADE,
    "UpgradeTarget",
    "SupportsSnapshotUpgrade",
    ShapeType::Boolean,
    2
);
element_schema!(
    TARGET_GLOBAL_MINOR_VERSION_UPGRADE,
    "UpgradeTarget",
    "SupportsGlobalMinorVersionUpgrade",
    ShapeType::Boolean,
    3
);

// One orderable instance option.
element_schema!(
    OPTION_OPTIMIZED_READS,
    "OrderableDBInstanceOption",
    "SupportsOptimizedReads",
    ShapeType::Boolean,
    0
);
element_schema!(
    OPTION_OPTIMIZED_WRITES,
    "OrderableDBInstanceOption",
    "SupportsOptimizedWrites",
    ShapeType::Boolean,
    1
);
element_schema!(
    OPTION_CUSTOM_PROCESSOR_FEATURES,
    "OrderableDBInstanceOption",
    "RequiresCustomProcessorFeatures",
    ShapeType::Boolean,
    2
);

// One DB cluster snapshot.
element_schema!(
    SNAPSHOT_FULL_SIZE_IN_BYTES,
    "DBClusterSnapshot",
    "FullSnapshotSizeInBytes",
    ShapeType::Long,
    0
);

// One DB instance.
element_schema!(
    INSTANCE_HTTP_ENDPOINT,
    "DBInstance",
    "HttpEndpointEnabled",
    ShapeType::Boolean,
    0
);

/// What the Data API HTTP endpoint element reports on a DB INSTANCE record: off, for every
/// instance of every engine.
///
/// The endpoint is a DB CLUSTER's — see this module's header for the members, the inputs and
/// the two toggles that are the whole published scope of it — so no DB instance has one to
/// enable and none can report it on. It is published as the flag's own scope rather than read
/// off the instance, exactly as the capability elements of a catalog record are: there is no
/// per-instance state behind it to read, because no operation of this door writes one.
const INSTANCE_HTTP_ENDPOINT_ENABLED: bool = false;

// One DB cluster.
element_schema!(
    CLUSTER_DOCDB_ANALYTICS,
    "DBCluster",
    "DocdbAnalyticsEnabled",
    ShapeType::Boolean,
    0
);
element_schema!(
    CLUSTER_CUSTOM_DATA_GROUP,
    "DBCluster",
    "CustomDataGroupPresent",
    ShapeType::Boolean,
    1
);
element_schema!(
    CLUSTER_ACTIVITY_STREAM_STATUS,
    "DBCluster",
    "DBActivityStreamStatus",
    ShapeType::String,
    2
);

/// What the analytics element reports on a DB CLUSTER record: off, for every cluster of every
/// engine this door serves.
///
/// No input of a create, a restore or a modify of this door turns the capability on and no
/// operation of it addresses one, so there is no per-cluster state behind the element to read
/// and no cluster it can be on for — it is published as the capability's own scope, exactly as
/// the Data API endpoint flag of an instance record is.
const CLUSTER_DOCDB_ANALYTICS_ENABLED: bool = false;

/// What the data-group element reports on a DB CLUSTER record: the cluster contains none.
///
/// The element says whether the cluster "contains data groups that you created"
/// (`DBCluster$CustomDataGroupPresent`, the one view of this door whose model declares a
/// member for it). A view that serves no operation creating a data group has no cluster that
/// contains one; a view that DOES declare the member keeps its own projection of it, which is
/// what the name guard below leaves alone.
const CLUSTER_CUSTOM_DATA_GROUP_PRESENT: bool = false;

/// The database-activity-stream state of a cluster on which none was ever started, as the
/// published value set of the state spells it (`ActivityStreamStatus`: `stopped`, `starting`,
/// `started`, `stopping` — `smithy_query(query="shape",shape="ActivityStreamStatus")` on the
/// view of this door that models the stream).
const ACTIVITY_STREAM_STOPPED: &str = "stopped";

/// The output shape of the cluster READ, whose records carry the activity-stream state: the
/// paginated report `DescribeDBClusters` answers with in every view of this door
/// (`smithy_query(query="operation",operation="DescribeDBClusters")` ->
/// `output_shape: DBClusterMessage`). Every call that CHANGES a cluster answers with its own
/// single-cluster result shape instead.
const CLUSTER_REPORT_SHAPE: &str = "DBClusterMessage";

/// Which answer of this door the record being written is part of — what tells the cluster
/// record a READ reports from the cluster's stored state apart from the one a cluster-changing
/// call answers with.
///
/// Read off the OUTPUT SHAPE and never off an operation's name ([`CLUSTER_REPORT_SHAPE`]), so
/// a view that binds the read under another name is scoped the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RecordScope {
    /// The report the cluster read answers with.
    ClusterReport,
    /// Every other answer this door serves a record in.
    Answer,
}

impl RecordScope {
    /// The scope of the records inside an output of shape `schema`.
    fn of(schema: &Schema) -> Self {
        if schema.shape_id().shape_name() == CLUSTER_REPORT_SHAPE {
            Self::ClusterReport
        } else {
            Self::Answer
        }
    }
}

/// What a record of this door reports that is kept by the SERVICE rather than written on the
/// record.
///
/// One element this door publishes is a number the response carries nowhere: the full size of
/// the data a DB CLUSTER SNAPSHOT holds, which the service that took the snapshot measured
/// when the copy was taken and keeps on its own record of it. The elements are published at
/// the serialize seam, which sees the response alone, so a service that answers with such a
/// record hands this door one reader of its own store
/// ([`CatalogElementsOperation::with_state`]); a service that hands it none publishes the
/// elements that are read off the record and leaves this one absent, rather than reporting a
/// size nothing measured.
pub trait DoorRecordState: Send + Sync + 'static {
    /// `FullSnapshotSizeInBytes` of the DB cluster snapshot named by `snapshot_arn`: the full
    /// size, in bytes, of the data that snapshot holds, or `None` for an ARN this service
    /// keeps no snapshot record for.
    ///
    /// Addressed by ARN because that is what the record itself names the snapshot by across
    /// every region a service keeps records in; an identifier alone is unique only within one
    /// of them.
    fn snapshot_full_size_in_bytes(&self, snapshot_arn: &str) -> Option<i64>;
}

/// A record this front door publishes elements of its own on: one of its published catalogs,
/// one DB instance, or one DB cluster.
///
/// Matched by SHAPE NAME: the three models of this one door declare these records under the
/// same names in their own namespaces, so one rule serves whichever view answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DoorRecord {
    /// `DBEngineVersion` — one published engine version.
    EngineVersion,
    /// `UpgradeTarget` — one version an engine version can be upgraded to.
    UpgradeTarget,
    /// `OrderableDBInstanceOption` — one orderable (version, class, storage type).
    OrderableOption,
    /// `DBClusterSnapshot` — one DB cluster snapshot, whatever operation answers with it.
    DbClusterSnapshot,
    /// `DBInstance` — one DB instance, whatever operation answers with it.
    DbInstance,
    /// `DBCluster` — one DB cluster, whatever operation answers with it.
    DbCluster,
}

impl DoorRecord {
    /// The record `schema` names, or `None` for every other structure.
    fn of(schema: &Schema) -> Option<Self> {
        match schema.shape_id().shape_name() {
            "DBEngineVersion" => Some(Self::EngineVersion),
            "UpgradeTarget" => Some(Self::UpgradeTarget),
            "OrderableDBInstanceOption" => Some(Self::OrderableOption),
            "DBClusterSnapshot" => Some(Self::DbClusterSnapshot),
            "DBInstance" => Some(Self::DbInstance),
            "DBCluster" => Some(Self::DbCluster),
            _ => None,
        }
    }

    /// The elements this door publishes on this record, for the engine, the release and the
    /// instance class the record itself reports ([`RecordIdentity`]).
    ///
    /// Two sources, by engine. An engine whose own control plane publishes the capability
    /// catalog these elements are read from ([`published_catalog`]) is answered from it,
    /// including the version components of the release, which that view's model declares no
    /// member for. Every other engine of this door is answered from the published scope of
    /// each capability ([`front_door_version_elements`],
    /// [`front_door_option_elements`]), for the engine, release and class the record names.
    ///
    /// A record that names no engine, or no release of it, gets none of them: the elements of
    /// one record are published together or not at all, so a client reading the record cannot
    /// find half a projection. The same holds for a record of a published catalog that names
    /// a RELEASE that catalog has no row for.
    ///
    /// A DB INSTANCE record is answered first and from neither source: its one element is the
    /// published scope of the Data API HTTP endpoint itself
    /// ([`INSTANCE_HTTP_ENDPOINT_ENABLED`]), which no member of the record narrows, so every
    /// instance of every engine carries it. A DB CLUSTER record is answered the same way for
    /// its two capability flags, and from the cluster's OWN stream state for the third — which
    /// only the record a cluster READ answers with carries (see this module's header). A DB
    /// CLUSTER SNAPSHOT record is answered from the resource itself too: the size the service
    /// that took the snapshot measured when the copy was taken ([`DoorRecordState`]), so a
    /// snapshot this service keeps no record of carries that one element nowhere rather than a
    /// size nothing measured.
    fn published_elements(
        self,
        identity: &RecordIdentity,
        scope: RecordScope,
        state: Option<&dyn DoorRecordState>,
    ) -> Vec<PublishedElement> {
        if self == Self::DbInstance {
            return vec![PublishedElement::Flag(
                &INSTANCE_HTTP_ENDPOINT,
                INSTANCE_HTTP_ENDPOINT_ENABLED,
            )];
        }
        if self == Self::DbClusterSnapshot {
            let size = identity
                .db_cluster_snapshot_arn
                .as_deref()
                .zip(state)
                .and_then(|(arn, state)| state.snapshot_full_size_in_bytes(arn));
            return size
                .map(|size| vec![PublishedElement::Size(&SNAPSHOT_FULL_SIZE_IN_BYTES, size)])
                .unwrap_or_default();
        }
        if self == Self::DbCluster {
            let mut published = vec![
                PublishedElement::Flag(
                    &CLUSTER_DOCDB_ANALYTICS,
                    CLUSTER_DOCDB_ANALYTICS_ENABLED,
                ),
                PublishedElement::Flag(
                    &CLUSTER_CUSTOM_DATA_GROUP,
                    CLUSTER_CUSTOM_DATA_GROUP_PRESENT,
                ),
            ];
            if scope == RecordScope::ClusterReport {
                let state = identity
                    .activity_stream_status
                    .clone()
                    .unwrap_or_else(|| ACTIVITY_STREAM_STOPPED.to_string());
                published.push(PublishedElement::Text(
                    &CLUSTER_ACTIVITY_STREAM_STATUS,
                    state,
                ));
            }
            return published;
        }
        let (Some(engine), Some(version)) = (
            identity.engine.as_deref(),
            identity.engine_version.as_deref(),
        ) else {
            return Vec::new();
        };
        let Some(catalog) = published_catalog(engine) else {
            return match self {
                Self::EngineVersion => front_door_version_elements(
                    engine,
                    version,
                    identity.major_engine_version.as_deref(),
                ),
                // An upgrade target of such a record: the version components of the TARGET's
                // own release, and the two upgrade capabilities of reaching it.
                Self::UpgradeTarget => front_door_target_elements(engine, version),
                Self::OrderableOption => front_door_option_elements(
                    engine,
                    version,
                    identity.db_instance_class.as_deref(),
                ),
                // Answered above, where a record of a resource leaves this function.
                Self::DbInstance | Self::DbCluster | Self::DbClusterSnapshot => Vec::new(),
            };
        };
        match self {
            Self::EngineVersion => {
                let Some(release) = (catalog.release)(version) else {
                    return Vec::new();
                };
                vec![
                    PublishedElement::Text(&VERSION_MINOR, release.minor.to_string()),
                    PublishedElement::Flag(&VERSION_RDS_PROXY, catalog.versions.rds_proxy),
                    PublishedElement::Flag(&VERSION_CLUSTER, catalog.versions.cluster),
                ]
            }
            Self::UpgradeTarget => {
                let Some(release) = (catalog.release)(version) else {
                    return Vec::new();
                };
                vec![
                    PublishedElement::Text(&TARGET_MAJOR, release.major.to_string()),
                    PublishedElement::Text(&TARGET_MINOR, release.minor.to_string()),
                    PublishedElement::Flag(
                        &TARGET_SNAPSHOT_UPGRADE,
                        catalog.versions.snapshot_upgrade,
                    ),
                ]
            }
            Self::OrderableOption => vec![
                PublishedElement::Flag(
                    &OPTION_OPTIMIZED_READS,
                    catalog.options.optimized_reads,
                ),
                PublishedElement::Flag(
                    &OPTION_OPTIMIZED_WRITES,
                    catalog.options.optimized_writes,
                ),
                PublishedElement::Flag(
                    &OPTION_CUSTOM_PROCESSOR_FEATURES,
                    catalog.options.requires_custom_processor_features,
                ),
            ],
            // Answered above, where a record of a resource leaves this function.
            Self::DbInstance | Self::DbCluster | Self::DbClusterSnapshot => Vec::new(),
        }
    }
}

/// The capability catalog ONE engine's own control plane publishes, as the elements above
/// are read from it.
///
/// It is the three answers a record needs: what every VERSION of that engine can do, what
/// every orderable OPTION of it offers, and the published row of one of its releases, which
/// carries that release's own version components.
struct PublishedCatalog {
    /// The capabilities every published version of the engine reports.
    versions: crate::docdb_engine_catalog::VersionCapabilities,
    /// The capabilities every orderable option of it reports.
    options: crate::docdb_engine_catalog::OptionCapabilities,
    /// The engine's published row for one release, or `None` for a release it does not
    /// publish.
    release: fn(&str) -> Option<&'static crate::docdb_engine_catalog::EngineVersion>,
}

/// The catalog `engine`'s own control plane publishes, or `None` for an engine this front
/// door answers from its OWN tables.
///
/// A LOOKUP by engine name rather than a comparison against one: the rule is about an
/// engine whose control plane publishes such a catalog, so another of this door's sibling
/// control planes is served by giving it a row here — which is what the open report on the
/// same elements for this door's own engines needs — rather than by widening a branch.
fn published_catalog(engine: &str) -> Option<PublishedCatalog> {
    if engine.eq_ignore_ascii_case(crate::docdb_engine_catalog::ENGINE) {
        return Some(PublishedCatalog {
            versions: crate::docdb_engine_catalog::VERSION_CAPABILITIES,
            options: crate::docdb_engine_catalog::OPTION_CAPABILITIES,
            release: crate::docdb_engine_catalog::engine_version,
        });
    }
    None
}

// =============================================================================
// The engines this door answers from its own tables
// =============================================================================

/// The elements an ENGINE-VERSION record of such an engine carries: the release within its
/// own line, the two capability flags every record of this door carries, and the two
/// binary-log flags a record of an engine whose storage a CLUSTER manages carries beside
/// them.
fn front_door_version_elements(
    engine: &str,
    version: &str,
    major: Option<&str>,
) -> Vec<PublishedElement> {
    let mut published = Vec::new();
    if let Some(minor) = major.and_then(|major| minor_release(version, major)) {
        published.push(PublishedElement::Text(
            &VERSION_MINOR,
            minor.to_string(),
        ));
    }
    published.push(PublishedElement::Flag(
        &VERSION_RDS_PROXY,
        offers_rds_proxy(engine),
    ));
    published.push(PublishedElement::Flag(
        &VERSION_CLUSTER,
        is_deployed_as_a_cluster(engine),
    ));
    if storage_is_managed_by_a_cluster(engine) {
        published.push(PublishedElement::Flag(
            &VERSION_ENHANCED_BINLOG,
            offers_enhanced_binlog(engine, version),
        ));
        published.push(PublishedElement::Flag(
            &VERSION_CHANGE_DATA_CAPTURE_STREAMS,
            offers_change_data_capture_streams(engine, version),
        ));
    }
    published
}

/// The elements an UPGRADE TARGET of a record of such an engine carries: the two version
/// components of the TARGET's own release, and the two upgrade capabilities of reaching it.
///
/// A target names the engine and the version it is a target OF and nothing else of the
/// release, so the line that release belongs to is read from the control plane that publishes
/// the engine's release numbering — the GRAPH engine of a sibling control plane
/// ([`crate::neptune_engine_releases::version_line_and_release`]), whose version IS its line
/// plus its release. Every other engine of this door numbers its releases its own way and
/// publishes the line only on the engine-version record (`MajorEngineVersion`, which an
/// upgrade target carries no member for), so a target of one carries none of these elements
/// rather than a line guessed from the version text.
fn front_door_target_elements(engine: &str, version: &str) -> Vec<PublishedElement> {
    if !engine.eq_ignore_ascii_case(crate::neptune_engine_releases::ENGINE) {
        return Vec::new();
    }
    let Some((line, release)) = crate::neptune_engine_releases::version_line_and_release(version)
    else {
        return Vec::new();
    };
    vec![
        PublishedElement::Text(&TARGET_MAJOR, line.to_string()),
        PublishedElement::Text(&TARGET_MINOR, release.to_string()),
        PublishedElement::Flag(&TARGET_SNAPSHOT_UPGRADE, GRAPH_ENGINE_UPGRADES_A_SNAPSHOT),
        PublishedElement::Flag(
            &TARGET_GLOBAL_MINOR_VERSION_UPGRADE,
            GRAPH_ENGINE_UPGRADES_A_GLOBAL_DATABASE_IN_ONE_REQUEST,
        ),
    ]
}

/// Whether an upgrade target of the graph engine reports that a SNAPSHOT can be upgraded
/// straight to it (`SupportsSnapshotUpgrade`).
///
/// That control plane upgrades a cluster IN PLACE — `ModifyDBCluster$EngineVersion` with
/// `AllowMajorVersionUpgrade` is the step it publishes — and its restore brings a snapshot
/// back on the version the snapshot holds, so no target of it is reached by upgrading a
/// snapshot. The document engine of the other sibling control plane states the same of every
/// one of its targets ([`crate::docdb_engine_catalog::VERSION_CAPABILITIES`]).
const GRAPH_ENGINE_UPGRADES_A_SNAPSHOT: bool = false;

/// Whether an upgrade target of the graph engine reports that a GLOBAL DATABASE's clusters can
/// be moved to it in one request (`SupportsGlobalMinorVersionUpgrade`).
///
/// A global database of that control plane is upgraded cluster by cluster — its secondary
/// clusters are detached, the primary is upgraded and the secondaries are created again — so
/// no target of it is reached by one upgrade of the global database itself.
const GRAPH_ENGINE_UPGRADES_A_GLOBAL_DATABASE_IN_ONE_REQUEST: bool = false;

/// The elements an ORDERABLE OPTION of such an engine carries: the two optimizations of the
/// combination, and whether an order of it must supply processor features.
///
/// An option names the class it is an option of, so a record that named none carries none of
/// them rather than the two optimizations answered for a class nobody asked about.
fn front_door_option_elements(
    engine: &str,
    version: &str,
    class: Option<&str>,
) -> Vec<PublishedElement> {
    let Some(class) = class else {
        return Vec::new();
    };
    vec![
        PublishedElement::Flag(
            &OPTION_OPTIMIZED_READS,
            offers_optimized_reads(engine, class),
        ),
        PublishedElement::Flag(
            &OPTION_OPTIMIZED_WRITES,
            offers_optimized_writes(engine, version, class),
        ),
        PublishedElement::Flag(
            &OPTION_CUSTOM_PROCESSOR_FEATURES,
            REQUIRES_CUSTOM_PROCESSOR_FEATURES,
        ),
    ]
}

/// `MinorEngineVersion` of a record whose `EngineVersion` is `version` and whose
/// `MajorEngineVersion` is `major`: the release WITHIN the line, which is what remains of the
/// version once its line and the dot after it are removed.
///
/// The two members are the two halves of one version string — a `5.7` line's `44-rds.<date>`
/// release, a `16` line's `4`, a `15.00` line's `4249.2.my_cev1` — so the element is read off
/// the record rather than restated. `None` where the record's version is not written as its
/// own line plus a release, in which case no element is written: a record states the release
/// it IS, never an invented one.
#[must_use]
pub fn minor_release<'a>(version: &'a str, major: &str) -> Option<&'a str> {
    let line = format!("{major}.");
    let minor = version.strip_prefix(line.as_str())?;
    (!minor.is_empty()).then_some(minor)
}

/// The engines of this door that Amazon RDS Proxy publishes support for, as `Engine` spells
/// them: Aurora MySQL, Aurora PostgreSQL, RDS for MariaDB, RDS for Microsoft SQL Server, RDS
/// for MySQL and RDS for PostgreSQL ("Amazon RDS Proxy", Amazon RDS User Guide).
const RDS_PROXY_ENGINES: [&str; 5] = [
    "mysql",
    "mariadb",
    "postgres",
    "aurora-mysql",
    "aurora-postgresql",
];

/// The prefix every Microsoft SQL Server edition's `Engine` value carries (`sqlserver-ee`,
/// `sqlserver-se`, `sqlserver-ex`, `sqlserver-web`, `sqlserver-dev-ee`), which is how the
/// whole engine family is named at once. The RDS Custom editions of it are named
/// `custom-sqlserver-*` and so carry this prefix nowhere.
const SQL_SERVER_PREFIX: &str = "sqlserver-";

/// Whether an engine version of `engine` reports that an Amazon RDS Proxy can front it
/// (`SupportsRDSProxy`).
///
/// A DB proxy is offered per ENGINE rather than per version ([`RDS_PROXY_ENGINES`]), and no
/// other engine of this door offers one — not the Oracle engines, not the Db2 engines, not
/// the RDS Custom engines whose host the customer owns, and not the document or graph engines
/// of the two sibling control planes, whose own catalogs state the same of their versions.
#[must_use]
pub fn offers_rds_proxy(engine: &str) -> bool {
    RDS_PROXY_ENGINES
        .iter()
        .any(|named| engine.eq_ignore_ascii_case(named))
        || engine.to_ascii_lowercase().starts_with(SQL_SERVER_PREFIX)
}

/// Whether an engine version of `engine` reports that a DB instance of it is itself deployed
/// as a DB CLUSTER (`SupportsCluster`).
///
/// This is NOT `OrderableDBInstanceOption$SupportsClusters`, a member the Amazon RDS model
/// DOES declare and which asks whether a DB instance of a CLASS "can be configured as a
/// Multi-AZ DB cluster": that one is answered per orderable combination — engine, class and
/// storage type together — by the orderable-option report itself. This element is answered per
/// engine version, and no engine version this door publishes is deployed as a cluster of its
/// own: an engine whose DB instance owns its storage is deployed stand-alone or as a Multi-AZ
/// pair, and an engine whose storage a CLUSTER manages publishes its instance as a MEMBER of
/// a cluster the cluster operations create — which is what the declared
/// `SupportsGlobalDatabases` and `SupportsDBClusterGroup` report of that cluster. The
/// document engine's own catalog states the same of its versions
/// ([`crate::docdb_engine_catalog::VERSION_CAPABILITIES`]).
#[must_use]
pub fn is_deployed_as_a_cluster(engine: &str) -> bool {
    let _ = engine;
    false
}

/// The engine of this door whose cluster keeps a BINARY LOG, as `Engine` spells it: the
/// binary log is a MySQL mechanism, and the engine whose storage a cluster manages and whose
/// server is MySQL is Aurora MySQL.
const BINARY_LOG_ENGINE: &str = "aurora-mysql";

/// The engines of this door whose storage a CLUSTER manages, as `Engine` spells them: both
/// Aurora editions, and the GRAPH engine of the sibling control plane this door answers for
/// ([`crate::neptune_engine_releases::ENGINE`]), whose instances are likewise members of a
/// cluster that owns their storage.
///
/// A record of any of them carries the two binary-log elements, whatever its own server
/// keeps: the door renders them on a record of a cluster-managed engine and reports them
/// UNSUPPORTED where that engine keeps no binary log to enhance or to read a stream off —
/// which is what a record of the engines whose server is not MySQL carries. The document
/// engine of the other sibling control plane is answered from its own catalog
/// ([`published_catalog`]) and so never reaches this list.
const CLUSTER_MANAGED_STORAGE_ENGINES: [&str; 3] = [
    BINARY_LOG_ENGINE,
    "aurora-postgresql",
    crate::neptune_engine_releases::ENGINE,
];

/// Whether a record of `engine` carries the two binary-log elements at all: an engine whose
/// storage a CLUSTER manages ([`CLUSTER_MANAGED_STORAGE_ENGINES`]), which is where the
/// recorded wire renders them.
fn storage_is_managed_by_a_cluster(engine: &str) -> bool {
    CLUSTER_MANAGED_STORAGE_ENGINES
        .iter()
        .any(|named| engine.eq_ignore_ascii_case(named))
}

/// The first Aurora MySQL version that publishes the ENHANCED BINARY LOG ("Setting up Aurora
/// MySQL enhanced binary log": available in Aurora MySQL version 3.03.1 and higher), written
/// as this door's catalogue writes an Aurora MySQL version.
const FIRST_ENHANCED_BINLOG_VERSION: &str = "8.0.mysql_aurora.3.03.1";

/// Whether the engine version `version` of `engine` reports the enhanced binary log
/// (`SupportsEnhancedBinlog`).
///
/// A binary log is a MySQL mechanism, so the capability is Aurora MySQL's alone — an Aurora
/// PostgreSQL version has no binary log to enhance, and neither has a version of the graph
/// engine of the sibling control plane — and it is the VERSION's: Aurora
/// publishes it from [`FIRST_ENHANCED_BINLOG_VERSION`], so an earlier build of the same
/// engine reports it unsupported rather than inheriting it from a later one.
#[must_use]
pub fn offers_enhanced_binlog(engine: &str, version: &str) -> bool {
    engine.eq_ignore_ascii_case(BINARY_LOG_ENGINE)
        && !crate::rds_cluster_parameters::engine_version_precedes(
            version,
            FIRST_ENHANCED_BINLOG_VERSION,
        )
}

/// Whether the engine version `version` of `engine` reports change-data-capture streams
/// (`SupportsChangeDataCaptureStreams`).
///
/// A change-data-capture stream is read off the cluster's BINARY LOG, so it is published for
/// the engine and the releases that publish the enhanced binary log
/// ([`offers_enhanced_binlog`]) and for no engine that keeps no binary log at all.
#[must_use]
pub fn offers_change_data_capture_streams(engine: &str, version: &str) -> bool {
    offers_enhanced_binlog(engine, version)
}

/// The engines that publish Amazon RDS OPTIMIZED READS ("Improving query performance for RDS
/// for MySQL with Amazon RDS Optimized Reads", and the MariaDB and PostgreSQL pages beside
/// it): the three engines whose DB instance places a query's temporary objects on its own
/// storage. An Aurora version's temporary objects are the cluster's, and the Oracle, Db2, SQL
/// Server, RDS Custom, document and graph engines publish no such feature.
const OPTIMIZED_READS_ENGINES: [&str; 3] = ["mysql", "mariadb", "postgres"];

/// The family-purpose letters of the classes this door reports Amazon RDS Optimized Reads and
/// Optimized Writes on: GENERAL PURPOSE (`m`) and MEMORY OPTIMIZED (`r`, `x`, `z`).
///
/// Both features need a host whose hardware carries them, and the published class lists state
/// those as whole families of those purposes (`db.m5d`, `db.m6gd`, `db.m6i`, `db.r5d`,
/// `db.r6gd`, `db.x2iedn`); the recorded wire answers both false on the compute-optimized and
/// burstable classes of an engine version that otherwise offers them.
const OPTIMIZED_CLASS_PURPOSES: [&str; 4] = ["m", "r", "x", "z"];

/// Whether an option of `engine` on the DB instance class `class` reports Optimized Reads
/// (`SupportsOptimizedReads`).
///
/// The feature places a query's temporary objects on the class's LOCAL NVMe SSD storage, so
/// its published scope has two parts and both are read: the ENGINE
/// ([`OPTIMIZED_READS_ENGINES`]) and the CLASS — a general-purpose or memory-optimized family
/// that carries local NVMe SSD storage, which is the class list that documentation publishes
/// and which names no compute-optimized or burstable family.
#[must_use]
pub fn offers_optimized_reads(engine: &str, class: &str) -> bool {
    OPTIMIZED_READS_ENGINES
        .iter()
        .any(|named| engine.eq_ignore_ascii_case(named))
        && instance_class_has_local_nvme_storage(class)
        && OPTIMIZED_CLASS_PURPOSES.contains(&instance_class_purpose(class))
}

/// The first RDS for MySQL version that publishes Amazon RDS OPTIMIZED WRITES ("Improving
/// write performance with Amazon RDS Optimized Writes": RDS for MySQL version 8.0.30 and
/// higher).
const FIRST_MYSQL_OPTIMIZED_WRITES_VERSION: &str = "8.0.30";

/// The first RDS for MariaDB version that publishes Optimized Writes (the same
/// documentation: MariaDB version 10.6 and higher).
const FIRST_MARIADB_OPTIMIZED_WRITES_VERSION: &str = "10.6";

/// Whether an option of `engine` version `version` on the class `class` reports Optimized
/// Writes (`SupportsOptimizedWrites`).
///
/// The feature writes a page to storage once instead of twice, and its published scope has
/// three parts, all read here: the ENGINE and its VERSION — RDS for MySQL from
/// [`FIRST_MYSQL_OPTIMIZED_WRITES_VERSION`] and RDS for MariaDB from
/// [`FIRST_MARIADB_OPTIMIZED_WRITES_VERSION`], the two engines whose instance owns the
/// storage a page is written to — and the CLASS, the families whose host carries the feature
/// ([`OPTIMIZED_CLASS_PURPOSES`]).
#[must_use]
pub fn offers_optimized_writes(engine: &str, version: &str, class: &str) -> bool {
    let published_from = if engine.eq_ignore_ascii_case("mysql") {
        FIRST_MYSQL_OPTIMIZED_WRITES_VERSION
    } else if engine.eq_ignore_ascii_case("mariadb") {
        FIRST_MARIADB_OPTIMIZED_WRITES_VERSION
    } else {
        return false;
    };
    !crate::rds_cluster_parameters::engine_version_precedes(version, published_from)
        && OPTIMIZED_CLASS_PURPOSES.contains(&instance_class_purpose(class))
}

/// Whether an order of a combination this door offers must SUPPLY processor features
/// (`RequiresCustomProcessorFeatures`).
///
/// None does: `CreateDBInstance$ProcessorFeatures` and every other create that takes them
/// declare the member OPTIONAL rather than `@required`, and an option's own
/// `AvailableProcessorFeatures` is documented as "a list of the available processor features
/// for the DB instance class" — what a caller may CHOOSE from, defaulting to the class's own
/// configuration when it chooses nothing. So every option reports it false, which is a
/// definite answer rather than the absence a client cannot read.
pub const REQUIRES_CUSTOM_PROCESSOR_FEATURES: bool = false;

/// The FAMILY part of the DB instance class `name`: the `m6gd` of `db.m6gd.8xlarge`, which the
/// published `db.<family>.<size>` naming puts between the two dots. Empty for a value that is
/// not written that way.
#[must_use]
pub fn instance_class_family(name: &str) -> &str {
    name.strip_prefix("db.")
        .and_then(|rest| rest.split('.').next())
        .unwrap_or_default()
}

/// The letters a DB instance class family OPENS with — the `m` of `m6gd`, the `x` of
/// `x2iedn`, the `t` of `t4g` — which is what the published instance-class naming states the
/// class's PURPOSE in: `t` burstable performance, `c` compute optimized, `m` general purpose,
/// and `r`, `x` and `z` memory optimized.
#[must_use]
pub fn instance_class_purpose(name: &str) -> &str {
    let family = instance_class_family(name);
    let letters = family
        .find(|character: char| !character.is_ascii_alphabetic())
        .unwrap_or(family.len());
    &family[..letters]
}

/// Whether the DB instance class `name` has LOCAL NVMe SSD storage, which is what Amazon RDS
/// Optimized Reads places its temporary objects on.
///
/// The published instance-class naming states it in the ATTRIBUTE letters that follow a
/// family's generation number: `d` there is local instance storage, which is what
/// `db.m5d.large`, `db.r6gd.2xlarge` and `db.x2iedn.xlarge` carry and what `db.m6i.large` and
/// `db.r7g.large` do not.
#[must_use]
pub fn instance_class_has_local_nvme_storage(name: &str) -> bool {
    instance_class_family(name)
        // The family is a prefix of letters, the generation number, then the attribute
        // letters; only the last of the three is read here.
        .trim_start_matches(|character: char| character.is_ascii_alphabetic())
        .contains('d')
}

/// What a record says about ITSELF, read off the members it writes: which engine it is a
/// record of, which release of it, the line that release belongs to, and — for a record of
/// one resource — the DB instance class it is an option of, the state of its activity stream
/// or the snapshot it is a record of.
///
/// Each is a modelled member of the record that carries it (`Engine`, `EngineVersion` on all
/// three catalog records; `MajorEngineVersion` on an engine-version record of the view whose
/// model declares it; `DBInstanceClass` on an option; `ActivityStreamStatus` on a DB cluster;
/// `DBClusterSnapshotArn` on a DB cluster snapshot), so the elements this module adds
/// are answered from the record's own content rather than from the request that asked for it —
/// one report carries records of several engines, versions and classes, and a record is
/// projected the same way whichever call reports it.
#[derive(Debug, Default)]
struct RecordIdentity {
    /// `Engine`.
    engine: Option<String>,
    /// `EngineVersion`.
    engine_version: Option<String>,
    /// `MajorEngineVersion`, the line the release belongs to.
    major_engine_version: Option<String>,
    /// `DBInstanceClass`, which only an orderable option carries.
    db_instance_class: Option<String>,
    /// `ActivityStreamStatus`, the state of the record's own database activity stream, which
    /// only a cluster record of the view that models the stream carries.
    activity_stream_status: Option<String>,
    /// `DBClusterSnapshotArn`, which only a DB cluster snapshot carries: the snapshot whose
    /// measured size the door reads ([`DoorRecordState`]).
    db_cluster_snapshot_arn: Option<String>,
    /// The names of the members the record itself wrote, out of the ones this module can
    /// publish ([`PUBLISHED_ELEMENTS`]) — what says an element is already the record's own.
    /// Only those names are kept: a record writes dozens of members and a handful of them are
    /// ever consulted.
    written: std::collections::BTreeSet<&'static str>,
}

/// Every element schema this module can write, which is the whole set the name guard has to
/// recognise on a record — the guard reads the names off these schemas rather than restating
/// them, so an element added above cannot escape it.
const PUBLISHED_ELEMENTS: [&Schema; 17] = [
    &VERSION_MINOR,
    &VERSION_RDS_PROXY,
    &VERSION_CLUSTER,
    &VERSION_ENHANCED_BINLOG,
    &VERSION_CHANGE_DATA_CAPTURE_STREAMS,
    &TARGET_MAJOR,
    &TARGET_MINOR,
    &TARGET_SNAPSHOT_UPGRADE,
    &TARGET_GLOBAL_MINOR_VERSION_UPGRADE,
    &OPTION_OPTIMIZED_READS,
    &OPTION_OPTIMIZED_WRITES,
    &OPTION_CUSTOM_PROCESSOR_FEATURES,
    &INSTANCE_HTTP_ENDPOINT,
    &CLUSTER_DOCDB_ANALYTICS,
    &CLUSTER_CUSTOM_DATA_GROUP,
    &CLUSTER_ACTIVITY_STREAM_STATUS,
    &SNAPSHOT_FULL_SIZE_IN_BYTES,
];

impl RecordIdentity {
    /// Note `value` when `schema` is one of the members this identity is read from, and note
    /// the member's name when it is one this module could publish.
    fn note(&mut self, schema: &Schema, value: &str) {
        match schema.member_name() {
            Some("Engine") => self.engine = Some(value.to_string()),
            Some("EngineVersion") => self.engine_version = Some(value.to_string()),
            Some("MajorEngineVersion") => self.major_engine_version = Some(value.to_string()),
            Some("DBInstanceClass") => self.db_instance_class = Some(value.to_string()),
            Some("ActivityStreamStatus") => self.activity_stream_status = Some(value.to_string()),
            Some("DBClusterSnapshotArn") => {
                self.db_cluster_snapshot_arn = Some(value.to_string());
            }
            _ => {}
        }
        self.note_written(schema);
    }

    /// Note that `schema`'s member was written, when its name is one this module could
    /// publish. A name it could not publish is not kept: nothing would ever ask about it.
    fn note_written(&mut self, schema: &Schema) {
        let Some(name) = schema.member_name() else {
            return;
        };
        for element in PUBLISHED_ELEMENTS {
            if element.member_name() == Some(name) {
                if let Some(published) = element.member_name() {
                    self.written.insert(published);
                }
                return;
            }
        }
    }

    /// Whether the record already wrote a member named `member` — in which case the view's own
    /// projection owns that element and this module publishes none.
    fn already_wrote(&self, member: Option<&str>) -> bool {
        member.is_some_and(|name| self.written.contains(&name))
    }
}

/// One output shape, serialized with every record this door publishes elements on carrying
/// them — the output's OWN shape included, when the operation answers with one
/// record rather than with a report holding them (the three custom engine version operations
/// answer with a `DBEngineVersion`).
///
/// Built by [`CatalogElementsOperation`]; there is no reason to name this type elsewhere.
pub struct CatalogElements<T> {
    /// The output as the handler built it.
    output: T,
    /// The schema of that output's own shape, which is what says whether the output IS one of
    /// the records this door publishes elements on.
    schema: &'static Schema,
    /// The reader of the serving service's own store, for the one element a record carries
    /// that the response does not ([`DoorRecordState`]); `None` for a service that hands the
    /// door none.
    state: Option<Arc<dyn DoorRecordState>>,
}

impl<T: SerializableStruct> SerializableStruct for CatalogElements<T> {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        let state = self.state.as_deref();
        let scope = RecordScope::of(self.schema);
        match DoorRecord::of(self.schema) {
            Some(record) => PublishedDoorRecord {
                record,
                inner: &self.output,
                scope,
                state,
            }
            .serialize_members(s),
            None => self.output.serialize_members(&mut CatalogSerializer {
                inner: s,
                noting: None,
                scope,
                state,
            }),
        }
    }
}

/// One BORROWED structure serialized with the same rule.
///
/// A structure NESTED under a wrapped output is re-wrapped so the rule reaches every depth:
/// a catalog record is never the output's own shape (it sits inside a list of them, and an
/// upgrade target inside a list inside one of those), and the codec walks a nested
/// structure with its OWN serializer, so the wrapper re-enters at each level. A service
/// that renders its whole protocol envelope itself reaches its output here too, and reaches
/// it as an answer rather than as the cluster read's report ([`RecordScope`]).
pub struct CatalogElementsRef<'a>(pub &'a dyn SerializableStruct);

impl SerializableStruct for CatalogElementsRef<'_> {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        ScopedStruct {
            inner: self.0,
            scope: RecordScope::Answer,
            state: None,
        }
        .serialize_members(s)
    }
}

/// One borrowed structure nested under a wrapped output, serialized with the same rule and
/// with the scope of the output it is part of, carrying the store reader down with it so a
/// record nested under the output reaches it too.
struct ScopedStruct<'a, 's> {
    /// The structure as the handler built it.
    inner: &'a dyn SerializableStruct,
    /// Which answer of this door the structure is part of.
    scope: RecordScope,
    /// The store reader, as [`CatalogElements`] holds it.
    state: Option<&'s dyn DoorRecordState>,
}

impl SerializableStruct for ScopedStruct<'_, '_> {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        self.inner.serialize_members(&mut CatalogSerializer {
            inner: s,
            noting: None,
            scope: self.scope,
            state: self.state,
        })
    }
}

/// One record this door publishes elements on, serialized as it publishes it: the record's
/// own modelled members first, then the elements of [`DoorRecord::published_elements`] the
/// record does not already carry a member for.
///
/// The record's `Engine`, `EngineVersion` and activity-stream state are read as the record
/// writes them, so the added elements are a function of the record itself.
struct PublishedDoorRecord<'a, 's> {
    /// Which record this is.
    record: DoorRecord,
    /// The record as the handler built it.
    inner: &'a dyn SerializableStruct,
    /// Which answer of this door the record is part of.
    scope: RecordScope,
    /// The store reader, for the one element that is not read off the record.
    state: Option<&'s dyn DoorRecordState>,
}

impl SerializableStruct for PublishedDoorRecord<'_, '_> {
    fn serialize_members(&self, s: &mut dyn ShapeSerializer) -> Result<(), SerdeError> {
        let mut identity = RecordIdentity::default();
        {
            let mut noting = CatalogSerializer {
                inner: &mut *s,
                noting: Some(&mut identity),
                scope: self.scope,
                state: self.state,
            };
            self.inner.serialize_members(&mut noting)?;
        }
        for element in self
            .record
            .published_elements(&identity, self.scope, self.state)
        {
            if identity.already_wrote(element.member_name()) {
                continue;
            }
            element.write(s)?;
        }
        Ok(())
    }
}

/// The serializer a wrapped output is walked with: every call is forwarded to the codec's
/// own serializer unchanged, except a STRUCTURE, which is re-entered — as a published
/// catalog record when its shape is one, and as a plain pass-through otherwise.
struct CatalogSerializer<'a, 'n, 's> {
    inner: &'a mut dyn ShapeSerializer,
    /// Where the members written at THIS level are noted, while the level is a catalog
    /// record's own; `None` everywhere else, so a nested list or structure notes nothing.
    noting: Option<&'n mut RecordIdentity>,
    /// Which answer of this door the records written through this serializer are part of.
    scope: RecordScope,
    /// The store reader, carried down every level so a record at any depth reaches it.
    state: Option<&'s dyn DoorRecordState>,
}

impl ShapeSerializer for CatalogSerializer<'_, '_, '_> {
    fn write_struct(
        &mut self,
        schema: &Schema,
        value: &dyn SerializableStruct,
    ) -> Result<(), SerdeError> {
        let state = self.state;
        match DoorRecord::of(schema) {
            Some(record) => self.inner.write_struct(
                schema,
                &PublishedDoorRecord {
                    record,
                    inner: value,
                    scope: self.scope,
                    state,
                },
            ),
            None => self.inner.write_struct(
                schema,
                &ScopedStruct {
                    inner: value,
                    scope: self.scope,
                    state,
                },
            ),
        }
    }

    fn write_list(
        &mut self,
        schema: &Schema,
        write_elements: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        let state = self.state;
        let scope = self.scope;
        self.inner.write_list(schema, &|inner| {
            write_elements(&mut CatalogSerializer {
                inner,
                noting: None,
                scope,
                state,
            })
        })
    }

    fn write_map(
        &mut self,
        schema: &Schema,
        write_entries: &dyn Fn(&mut dyn ShapeSerializer) -> Result<(), SerdeError>,
    ) -> Result<(), SerdeError> {
        let state = self.state;
        let scope = self.scope;
        self.inner.write_map(schema, &|inner| {
            write_entries(&mut CatalogSerializer {
                inner,
                noting: None,
                scope,
                state,
            })
        })
    }

    /// One of the two kinds of element this module publishes, so the member's NAME is noted:
    /// an element the record already carries is the view's own ([`RecordIdentity`]).
    fn write_boolean(&mut self, schema: &Schema, value: bool) -> Result<(), SerdeError> {
        if let Some(identity) = self.noting.as_deref_mut() {
            identity.note_written(schema);
        }
        self.inner.write_boolean(schema, value)
    }

    fn write_byte(&mut self, schema: &Schema, value: i8) -> Result<(), SerdeError> {
        self.inner.write_byte(schema, value)
    }

    fn write_short(&mut self, schema: &Schema, value: i16) -> Result<(), SerdeError> {
        self.inner.write_short(schema, value)
    }

    fn write_integer(&mut self, schema: &Schema, value: i32) -> Result<(), SerdeError> {
        self.inner.write_integer(schema, value)
    }

    fn write_long(&mut self, schema: &Schema, value: i64) -> Result<(), SerdeError> {
        self.inner.write_long(schema, value)
    }

    fn write_float(&mut self, schema: &Schema, value: f32) -> Result<(), SerdeError> {
        self.inner.write_float(schema, value)
    }

    fn write_double(&mut self, schema: &Schema, value: f64) -> Result<(), SerdeError> {
        self.inner.write_double(schema, value)
    }

    fn write_big_integer(&mut self, schema: &Schema, value: &BigInteger) -> Result<(), SerdeError> {
        self.inner.write_big_integer(schema, value)
    }

    fn write_big_decimal(&mut self, schema: &Schema, value: &BigDecimal) -> Result<(), SerdeError> {
        self.inner.write_big_decimal(schema, value)
    }

    /// The one read this serializer takes beside forwarding: the members a record names
    /// itself by and the state it reports ([`RecordIdentity`]), which decide the elements
    /// written after its members — and the member's own NAME, which decides whether the
    /// record already carries one of them.
    fn write_string(&mut self, schema: &Schema, value: &str) -> Result<(), SerdeError> {
        if let Some(identity) = self.noting.as_deref_mut() {
            identity.note(schema, value);
        }
        self.inner.write_string(schema, value)
    }

    fn write_blob(&mut self, schema: &Schema, value: &[u8]) -> Result<(), SerdeError> {
        self.inner.write_blob(schema, value)
    }

    fn write_timestamp(&mut self, schema: &Schema, value: &DateTime) -> Result<(), SerdeError> {
        self.inner.write_timestamp(schema, value)
    }

    fn write_document(&mut self, schema: &Schema, value: &Document) -> Result<(), SerdeError> {
        self.inner.write_document(schema, value)
    }

    /// The member's own NAME is noted here too: a member the record rendered as an explicit
    /// null is still the record's own, so an element of that name is not published beside it.
    fn write_null(&mut self, schema: &Schema) -> Result<(), SerdeError> {
        if let Some(identity) = self.noting.as_deref_mut() {
            identity.note_written(schema);
        }
        self.inner.write_null(schema)
    }
}

/// One modelled operation served with every catalog record of its response carrying the
/// elements this front door publishes on it.
pub struct CatalogElementsOperation<O> {
    /// The operation that serves the call.
    operation: O,
    /// The protocol envelope the framework renders a pre-dispatch failure of this operation
    /// in — the same value the generated shim passes.
    pre_dispatch: PreDispatchProtocol<'static>,
    /// The reader of the serving service's own store, for the one element a record carries
    /// that the response does not ([`DoorRecordState`]).
    state: Option<Arc<dyn DoorRecordState>>,
}

impl<O> CatalogElementsOperation<O> {
    /// Wrap one operation, already constructed from the shared engine, whose pre-dispatch
    /// failures render in `pre_dispatch`.
    pub fn new(operation: O, pre_dispatch: PreDispatchProtocol<'static>) -> Self {
        Self {
            operation,
            pre_dispatch,
            state: None,
        }
    }

    /// The same, with the reader the serving service answers the one element that is not on
    /// the record from ([`DoorRecordState`]).
    pub fn with_state(
        operation: O,
        pre_dispatch: PreDispatchProtocol<'static>,
        state: Arc<dyn DoorRecordState>,
    ) -> Self {
        Self {
            operation,
            pre_dispatch,
            state: Some(state),
        }
    }
}

impl<O: Operation> Operation for CatalogElementsOperation<O> {
    type Input = O::Input;
    type Output = CatalogElements<O::Output>;
    type Error = O::Error;

    const NAME: &'static str = O::NAME;
    const INPUT_SCHEMA: &'static Schema = O::INPUT_SCHEMA;
    const OUTPUT_SCHEMA: &'static Schema = O::OUTPUT_SCHEMA;
    const SUCCESS_STATUS: u16 = O::SUCCESS_STATUS;

    async fn handle(
        &self,
        input: Self::Input,
        ctx: &OperationContext<'_>,
    ) -> Result<Self::Output, Self::Error> {
        // The handler's own answer, untouched: only how it is RENDERED changes.
        self.operation
            .handle(input, ctx)
            .await
            .map(|output| CatalogElements {
                output,
                schema: O::OUTPUT_SCHEMA,
                state: self.state.clone(),
            })
    }
}

impl<O> ErasedOperation for CatalogElementsOperation<O>
where
    O: Operation + ErasedOperation,
{
    fn run<'r>(
        &'r self,
        svc: &'r dyn Service,
        req: &'r RtRequest,
        ctx: &'r OperationContext<'r>,
    ) -> BoxFuture<'r, RtResponse> {
        Box::pin(async move {
            // The framework's own per-request sequence, driven with THIS wrapper as the
            // operation: the handler it calls is the wrapped one, so the only difference is
            // the serializer the output is written with.
            smithy_server_runtime::run_operation_http(self, svc, req, ctx, self.pre_dispatch).await
        })
    }

    fn auth_schemes(&self) -> Option<&'static [&'static str]> {
        // The wrapped operation's modelled schemes: wrapping must not change which
        // credentials sign a call.
        self.operation.auth_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        instance_class_family, instance_class_has_local_nvme_storage, instance_class_purpose,
        is_deployed_as_a_cluster, minor_release, offers_change_data_capture_streams,
        offers_enhanced_binlog, offers_optimized_reads, offers_optimized_writes,
        offers_rds_proxy, storage_is_managed_by_a_cluster, DoorRecord, PublishedElement,
        RecordIdentity, RecordScope, ACTIVITY_STREAM_STOPPED,
    };

    /// The elements `record` publishes for a record that wrote `written` and reports
    /// `activity_stream_status`, each as (name, text) — the text being what the element's own
    /// kind writes on the wire.
    fn published(
        record: DoorRecord,
        scope: RecordScope,
        activity_stream_status: Option<&str>,
        written: &[&'static str],
    ) -> Vec<(String, String)> {
        let mut identity = RecordIdentity {
            activity_stream_status: activity_stream_status.map(str::to_string),
            ..RecordIdentity::default()
        };
        for name in written {
            identity.written.insert(name);
        }
        record
            .published_elements(&identity, scope, None)
            .into_iter()
            .filter(|element| !identity.already_wrote(element.member_name()))
            .map(|element| {
                let name = element.member_name().unwrap_or_default().to_string();
                let text = match &element {
                    PublishedElement::Flag(_, value) => value.to_string(),
                    PublishedElement::Text(_, value) => value.clone(),
                    PublishedElement::Size(_, value) => value.to_string(),
                };
                (name, text)
            })
            .collect()
    }

    /// RULE: the name guard recognises every element this module can write — it reads the
    /// names off the element schemas themselves, so an element added to one record cannot be
    /// published beside a member of that name on a view whose model declares it.
    #[test]
    fn the_name_guard_recognises_every_element_this_module_writes() {
        for element in super::PUBLISHED_ELEMENTS {
            let name = element
                .member_name()
                .expect("every element schema is a member schema and names its member");
            let mut identity = RecordIdentity::default();
            assert!(
                !identity.already_wrote(Some(name)),
                "case {name}: a record that wrote nothing has written no member of this name"
            );
            identity.note_written(element);
            assert!(
                identity.already_wrote(Some(name)),
                "case {name}: a record that wrote this member must be seen to have written it, \
                 or the element would be published twice"
            );
        }
    }

    /// RULE: a cluster record carries the two capability flags off, carries the cluster's own
    /// activity-stream state exactly where a cluster READ reports it, and carries no element
    /// whose name the record itself already wrote.
    #[test]
    fn a_cluster_record_publishes_the_elements_the_door_renders_on_it() {
        for (case, scope, status, written, expected) in [
            (
                "the record a cluster read reports, no stream ever started",
                RecordScope::ClusterReport,
                None,
                &[] as &[&str],
                vec![
                    ("DocdbAnalyticsEnabled", "false"),
                    ("CustomDataGroupPresent", "false"),
                    ("DBActivityStreamStatus", ACTIVITY_STREAM_STOPPED),
                ],
            ),
            (
                "the record a cluster read reports, a stream started on the cluster",
                RecordScope::ClusterReport,
                Some("started"),
                &[],
                vec![
                    ("DocdbAnalyticsEnabled", "false"),
                    ("CustomDataGroupPresent", "false"),
                    ("DBActivityStreamStatus", "started"),
                ],
            ),
            (
                "the record a cluster-changing call answers with",
                RecordScope::Answer,
                None,
                &[],
                vec![
                    ("DocdbAnalyticsEnabled", "false"),
                    ("CustomDataGroupPresent", "false"),
                ],
            ),
            (
                "a view whose model declares the data-group member itself",
                RecordScope::ClusterReport,
                None,
                &["CustomDataGroupPresent"],
                vec![
                    ("DocdbAnalyticsEnabled", "false"),
                    ("DBActivityStreamStatus", ACTIVITY_STREAM_STOPPED),
                ],
            ),
        ] {
            let actual = published(DoorRecord::DbCluster, scope, status, written);
            let expected: Vec<(String, String)> = expected
                .into_iter()
                .map(|(name, text)| (name.to_string(), text.to_string()))
                .collect();
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the cluster elements {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: an instance record carries the Data API endpoint flag off, whatever answer it is
    /// part of, and the cluster read's scope changes nothing about it.
    #[test]
    fn an_instance_record_publishes_the_endpoint_flag_in_every_answer() {
        for (case, scope) in [
            ("the record a read reports", RecordScope::ClusterReport),
            ("the record a create answers with", RecordScope::Answer),
        ] {
            let actual = published(DoorRecord::DbInstance, scope, None, &[]);
            assert_eq!(
                actual,
                vec![("HttpEndpointEnabled".to_string(), "false".to_string())],
                "case {case:?}: expected the instance's endpoint flag, got {actual:?}"
            );
        }
    }

    /// RULE: the records of the cluster READ's own output are the ones scoped as that report;
    /// every other output this door answers with carries records of an answer.
    #[test]
    fn the_cluster_read_is_the_output_whose_records_report_stream_state() {
        for (case, output, expected) in [
            (
                "the paginated cluster report",
                "DBClusterMessage",
                RecordScope::ClusterReport,
            ),
            (
                "a create's single-cluster result",
                "CreateDBClusterResult",
                RecordScope::Answer,
            ),
            (
                "the paginated instance report",
                "DBInstanceMessage",
                RecordScope::Answer,
            ),
        ] {
            let schema = ::aws_smithy_schema::Schema::new_struct(
                ::aws_smithy_schema::ShapeId::from_static(
                    "com.amazonaws.rds#Output",
                    "com.amazonaws.rds",
                    output,
                ),
                ::aws_smithy_schema::ShapeType::Structure,
                &[],
            );
            let actual = RecordScope::of(&schema);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the records of {output} to be scoped {expected:?}, \
                 got {actual:?}"
            );
        }
    }

    /// `MinorEngineVersion` is the release the record's own version names within its line,
    /// whichever form that engine writes a version in — and nothing at all for a version that
    /// is not written as its line plus a release.
    #[test]
    fn the_minor_release_is_the_part_of_a_version_after_its_own_line() {
        // Rows differ along what the rule generalises over: a two-component line, a
        // one-component line, a release carrying its own dots, a release that is not numeric,
        // and the two forms that name no release of the line at all.
        for (case, version, major, expected) in [
            ("a three-component version", "8.0.39", "8.0", Some("39")),
            ("a one-component line", "16.4", "16", Some("4")),
            (
                "a dated extended-support build",
                "5.7.44-rds.20250213",
                "5.7",
                Some("44-rds.20250213"),
            ),
            (
                "an Aurora release train",
                "8.0.mysql_aurora.3.10.3",
                "8.0",
                Some("mysql_aurora.3.10.3"),
            ),
            (
                "a custom engine version's name",
                "15.00.4249.2.my_cev1",
                "15.00",
                Some("4249.2.my_cev1"),
            ),
            ("a document-engine release", "3.6.0", "3.6", Some("0")),
            ("a version that IS its line", "19", "19", None),
            ("a version of another line", "16.4", "15", None),
        ] {
            let read = minor_release(version, major);
            assert_eq!(
                read, expected,
                "case {case:?}: expected {expected:?} for {version} of line {major}, got \
                 {read:?}"
            );
        }
    }

    /// A DB proxy is the ENGINE's capability, and no engine version is deployed as a cluster
    /// of its own.
    #[test]
    fn the_proxy_and_cluster_elements_answer_the_engine_they_are_asked_about() {
        for (case, engine, proxy) in [
            ("RDS for MySQL", "mysql", true),
            ("RDS for MariaDB", "mariadb", true),
            ("RDS for PostgreSQL", "postgres", true),
            ("a Microsoft SQL Server edition", "sqlserver-se", true),
            ("another SQL Server edition", "sqlserver-dev-ee", true),
            ("Aurora MySQL", "aurora-mysql", true),
            ("Aurora PostgreSQL", "aurora-postgresql", true),
            ("RDS for Oracle", "oracle-se2", false),
            ("RDS for Db2", "db2-se", false),
            ("RDS Custom for Oracle", "custom-oracle-ee", false),
            ("RDS Custom for SQL Server", "custom-sqlserver-ee", false),
            ("the document engine", "docdb", false),
            ("the graph engine", "neptune", false),
        ] {
            assert_eq!(
                offers_rds_proxy(engine),
                proxy,
                "case {case:?}: expected SupportsRDSProxy {proxy} for {engine}"
            );
            assert!(
                !is_deployed_as_a_cluster(engine),
                "case {case:?}: no version of {engine} is deployed as a cluster of its own"
            );
        }
    }

    /// The binary-log capabilities are Aurora MySQL's, from the release that publishes the
    /// enhanced binary log.
    #[test]
    fn the_binary_log_elements_answer_the_release_they_are_asked_about() {
        for (case, engine, version, expected) in [
            (
                "a current Aurora MySQL 3 release",
                "aurora-mysql",
                "8.0.mysql_aurora.3.10.3",
                true,
            ),
            (
                "the first release that publishes it",
                "aurora-mysql",
                "8.0.mysql_aurora.3.03.1",
                true,
            ),
            (
                "an earlier release of the same line",
                "aurora-mysql",
                "8.0.mysql_aurora.3.02.3",
                false,
            ),
            (
                "an Aurora MySQL 5.7 release",
                "aurora-mysql",
                "5.7.mysql_aurora.2.11.6",
                false,
            ),
            (
                "an Aurora PostgreSQL release, which keeps no binary log",
                "aurora-postgresql",
                "16.4",
                false,
            ),
            (
                "a release of the graph engine, whose cluster keeps no binary log",
                "neptune",
                "1.4.8.0",
                false,
            ),
            (
                "an engine whose DB instance owns its storage",
                "mysql",
                "8.0.39",
                false,
            ),
        ] {
            assert_eq!(
                offers_enhanced_binlog(engine, version),
                expected,
                "case {case:?}: expected SupportsEnhancedBinlog {expected} for {engine} \
                 {version}"
            );
            assert_eq!(
                offers_change_data_capture_streams(engine, version),
                expected,
                "case {case:?}: a change-data-capture stream is read off that same log"
            );
        }
    }

    /// Which engines' records carry the two binary-log elements at all: the ones whose
    /// storage a CLUSTER manages, whatever their own server keeps.
    #[test]
    fn the_binary_log_elements_are_published_on_a_cluster_managed_engine() {
        // Rows differ along what the rule generalises over: the cluster engine whose server
        // keeps a binary log, the one whose server does not, the cluster engine of a sibling
        // control plane, and engines whose DB instance owns its storage.
        for (case, engine, published) in [
            ("Aurora MySQL", "aurora-mysql", true),
            ("Aurora PostgreSQL", "aurora-postgresql", true),
            ("the graph engine", "neptune", true),
            ("the graph engine, however spelled", "NEPTUNE", true),
            ("RDS for MySQL", "mysql", false),
            ("RDS for PostgreSQL", "postgres", false),
            ("RDS for Oracle", "oracle-se2", false),
            ("a Microsoft SQL Server edition", "sqlserver-se", false),
            ("RDS Custom for SQL Server", "custom-sqlserver-ee", false),
        ] {
            assert_eq!(
                storage_is_managed_by_a_cluster(engine),
                published,
                "case {case:?}: expected the binary-log elements to be published {published} \
                 for {engine}"
            );
        }
    }

    /// The two optimizations answer the engine, the release and the class of the combination.
    #[test]
    fn the_optimization_elements_answer_the_combination_they_are_asked_about() {
        for (case, engine, version, class, reads, writes) in [
            (
                "a memory-optimized local-NVMe class of an engine that publishes both",
                "mysql",
                "8.0.39",
                "db.r5d.8xlarge",
                true,
                true,
            ),
            (
                "a general-purpose local-NVMe class",
                "mysql",
                "8.0.39",
                "db.m5d.4xlarge",
                true,
                true,
            ),
            (
                "the same class one release below the published write floor",
                "mysql",
                "8.0.28",
                "db.r5d.8xlarge",
                true,
                false,
            ),
            (
                "the published write floor",
                "mysql",
                "8.0.30",
                "db.r5d.8xlarge",
                true,
                true,
            ),
            (
                "the published MariaDB write floor",
                "mariadb",
                "10.6.20",
                "db.r5d.8xlarge",
                true,
                true,
            ),
            (
                "one release below the MariaDB write floor",
                "mariadb",
                "10.5.28",
                "db.r5d.8xlarge",
                true,
                false,
            ),
            (
                "a compute-optimized local-NVMe class",
                "mysql",
                "8.0.39",
                "db.c6gd.12xlarge",
                false,
                false,
            ),
            (
                "a burstable class",
                "mysql",
                "8.0.39",
                "db.t4g.large",
                false,
                false,
            ),
            (
                "a memory-optimized class without local NVMe storage",
                "mysql",
                "8.0.39",
                "db.r6i.large",
                false,
                true,
            ),
            (
                "an engine that publishes Optimized Reads and not Optimized Writes",
                "postgres",
                "16.4",
                "db.m5d.4xlarge",
                true,
                false,
            ),
            (
                "an engine that publishes neither",
                "oracle-se2",
                "19.0.0.0.ru-2024-10.rur-2024-10.r1",
                "db.r5d.8xlarge",
                false,
                false,
            ),
            (
                "the serverless capacity class of a cluster engine",
                "aurora-postgresql",
                "16.6",
                "db.serverless",
                false,
                false,
            ),
        ] {
            assert_eq!(
                offers_optimized_reads(engine, class),
                reads,
                "case {case:?}: expected SupportsOptimizedReads {reads} for {engine} {class}"
            );
            assert_eq!(
                offers_optimized_writes(engine, version, class),
                writes,
                "case {case:?}: expected SupportsOptimizedWrites {writes} for {engine} \
                 {version} {class}"
            );
        }
    }

    /// The published `db.<family>.<size>` naming, read once for this whole front door.
    #[test]
    fn a_class_name_is_read_as_the_published_naming_writes_it() {
        for (case, class, family, purpose, nvme) in [
            ("an Intel general-purpose class", "db.m5.large", "m5", "m", false),
            (
                "its local-NVMe sibling",
                "db.m5d.large",
                "m5d",
                "m",
                true,
            ),
            (
                "a Graviton compute class with local NVMe",
                "db.c6gd.12xlarge",
                "c6gd",
                "c",
                true,
            ),
            (
                "a memory-optimized line of its own, with local NVMe storage",
                "db.x2iedn.xlarge",
                "x2iedn",
                "x",
                true,
            ),
            ("a burstable Graviton class", "db.t4g.micro", "t4g", "t", false),
            (
                "the serverless capacity class",
                "db.serverless",
                "serverless",
                "serverless",
                false,
            ),
            ("a value not written that way", "m5.large", "", "", false),
        ] {
            assert_eq!(
                instance_class_family(class),
                family,
                "case {case:?}: expected family {family:?} of {class}"
            );
            assert_eq!(
                instance_class_purpose(class),
                purpose,
                "case {case:?}: expected purpose {purpose:?} of {class}"
            );
            assert_eq!(
                instance_class_has_local_nvme_storage(class),
                nvme,
                "case {case:?}: expected local NVMe storage {nvme} for {class}"
            );
        }
    }
}
