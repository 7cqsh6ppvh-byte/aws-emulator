// SPDX-License-Identifier: CC0-1.0

//! The operations of this service that answer with a DB CLUSTER or a DB INSTANCE record,
//! served with the elements the shared `rds` Query front door publishes on those records.
//!
//! A cluster record of this door carries `DocdbAnalyticsEnabled` and `CustomDataGroupPresent`
//! on every answer that holds one and the cluster's `DBActivityStreamStatus` on the record a
//! cluster READ answers with; an instance record carries `HttpEndpointEnabled`. None of those
//! names is a member of this view's model
//! (`smithy_query(query="shape",shape="DBCluster,DBInstance")`), so no handler of this crate
//! can write one: a generated shape is validated against its model shape member for member.
//! They are written at the one seam a response of this door is rendered through, in the crate
//! the three views of this door share
//! (`service_common::rds_front_door_catalog_elements`, whose module documentation states the
//! rule and the published scope of every element), which is where the Amazon RDS view of this
//! same door serves its operations from too
//! (`services/service-com-amazonaws-rds-amazonrdsv19/src/service/management_events.rs`).
//!
//! The table below holds the SAME operations the generated routing table holds, under the same
//! keys and each constructed from the same shared engine, so routing stays the model's and the
//! only difference is the serializer the output is written with. What decides which operations
//! are in it is the RECORD and not the call: every operation whose response carries one of
//! those two records is served through it, the creates and the reads as much as the restores,
//! the failover and the stop — so a client reading a cluster or an instance off any of them
//! finds the same record. The operations that answer with neither carry nothing this seam
//! writes and are left with the generated table's own;
//! `tests/all/front_door_record_elements.rs` holds the list to the model's own operation set,
//! in both directions.

use std::sync::Arc;

use ::service_common::query_error_envelope::RequestIdReportingOperation;
use ::service_common::rds_front_door_catalog_elements::CatalogElementsOperation;
use smithy_server_runtime::{
    ErasedOperation, Operation, OperationRoutingTable, PreDispatchProtocol,
};

use super::query_error_envelope::with_request_id;

/// The envelope the framework renders a pre-dispatch failure of one of these operations in:
/// this service speaks `awsQuery` (not the EC2 dialect), which is the same value the generated
/// per-operation shim passes.
const QUERY_ENVELOPE: PreDispatchProtocol<'static> = PreDispatchProtocol::Query { ec2: false };

/// Wire one `crate::ops::<module>::<Operation>` per line into `table`, under its own modelled
/// name — the routing key the protocol resolves and the key the generated table is keyed by —
/// serving it with the elements this front door publishes on the records of its response, and
/// reporting the request id on whatever it answered exactly as this service reports it on an
/// operation reached through the generated table
/// ([`with_request_id`](super::query_error_envelope::with_request_id), applied through the
/// shared wrapper for an operation a service serves already wrapped).
macro_rules! serve_with_published_elements {
    (
        $table:expr, $engine:expr,
        $( $module:ident :: $operation:ident ),* $(,)?
    ) => {{
        $(
            $table.add_operation(
                <crate::ops::$module::$operation<Eng> as Operation>::NAME,
                Box::new(RequestIdReportingOperation::reported(
                    CatalogElementsOperation::new(
                        crate::ops::$module::$operation::new(Arc::clone($engine)),
                        QUERY_ENVELOPE,
                    ),
                    with_request_id,
                )) as Box<dyn ErasedOperation>,
            );
        )*
    }};
}

/// Every operation of this service that answers with a DB cluster or a DB instance record,
/// each constructed from the shared engine and served with this door's published record
/// elements.
pub fn published_record_table<Eng: Send + Sync + 'static>(
    engine: &Arc<Eng>,
) -> OperationRoutingTable {
    let mut table = OperationRoutingTable::new();
    serve_with_published_elements!(
        table,
        engine,
        // The operations that answer with a DB cluster record.
        create_db_cluster::CreateDBCluster,
        delete_db_cluster::DeleteDBCluster,
        describe_db_clusters::DescribeDBClusters,
        failover_db_cluster::FailoverDBCluster,
        modify_db_cluster::ModifyDBCluster,
        restore_db_cluster_from_snapshot::RestoreDBClusterFromSnapshot,
        restore_db_cluster_to_point_in_time::RestoreDBClusterToPointInTime,
        start_db_cluster::StartDBCluster,
        stop_db_cluster::StopDBCluster,
        // The operations that answer with a DB instance record.
        create_db_instance::CreateDBInstance,
        delete_db_instance::DeleteDBInstance,
        describe_db_instances::DescribeDBInstances,
        modify_db_instance::ModifyDBInstance,
        reboot_db_instance::RebootDBInstance,
    );
    table
}
