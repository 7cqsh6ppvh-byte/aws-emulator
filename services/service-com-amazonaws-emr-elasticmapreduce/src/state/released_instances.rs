// SPDX-License-Identifier: CC0-1.0

//! The Amazon EC2 instances a cluster RELEASES when it shuts down without being told to.
//!
//! One concern of this service's state, and the mirror of [`super::cluster_instances`]: that
//! module asks the service that owns instances for a cluster's capacity, and this one gives it
//! back.
//!
//! "The cluster runs the steps specified. After the steps complete, the cluster stops" and
//! "all Amazon EC2 instances have been terminated" is what the end of a cluster's collections
//! means (`RunJobFlow` doc, `InstanceGroupState`) — so the instances of a cluster that has
//! stopped are terminated wherever that stop came from: the `TerminateJobFlows` call that
//! asks for it releases them as it begins the shutdown, and a cluster that shuts ITSELF down
//! — its queue has run, its auto-termination timer elapsed, a step or a bootstrap action
//! failed — owes exactly the same release at the instant the clock takes it out of its active
//! states, whether or not anybody called. A cluster this service reports as gone whose
//! instances Amazon EC2 still reports as running would be a cluster that was never really
//! released: its nodes would keep their addresses, their volumes and their membership of the
//! security groups the launch named ([`super::node_security_groups`]), which is also why the
//! documented teardown of those groups — revoke the rules, then delete the groups — cannot
//! converge for a caller that waited for its cluster to end.
//!
//! The instances are Amazon EC2's resource, so the release is made THERE, over the in-process
//! callback, with no guard of this store held. This settling asks for each instance ONCE: the
//! record remembers that it has ([`ClusterInstanceRecord::ec2_release_asked`]), so a cluster
//! that is reported again asks Amazon EC2 for nothing more — and a call Amazon EC2 did not
//! take gives that mark back, so a release that was not made is still owed. The calls the
//! operations make for themselves ([`super::terminate_cluster_instances`], from
//! `TerminateJobFlows` and from a resize that releases instances past a lowered target) are
//! left as they are: they release the capacity at once, and whatever of it Amazon EC2 did not
//! take is still owed here.

use super::*;

/// How many clusters' releases may wait to be made in Amazon EC2 at once: a backstop on this
/// process's memory. One cluster is released once ever, and the cluster map is bounded
/// ([`MAX_CLUSTERS`]), so this is far above what can really queue. Nothing is dropped when it
/// is reached — the release a cluster is owed stays owed, and the next settling queues it.
const MAX_PENDING_INSTANCE_RELEASES: usize = 2 * MAX_CLUSTERS;

/// One release waiting to be made in Amazon EC2.
#[derive(Debug, Clone)]
pub struct InstanceRelease {
    /// The cluster whose capacity it is, which is what a refused release is reported against.
    pub cluster_id: String,
    /// The Amazon EC2 instances to terminate.
    pub ec2_instance_ids: Vec<String>,
}

impl ComAmazonawsEmrElasticmapreduceState {
    /// Queue the release every cluster that is no longer ACTIVE owes for the instances it has
    /// not given back yet, as of the states the store now holds.
    ///
    /// A cluster is no longer active from the moment its shutdown BEGINS — it "is shutting
    /// down" (`ClusterState`), and its capacity is what it is shutting down — so the release
    /// is owed from that state on, whoever moved the cluster there: a cluster the clock took
    /// down is released exactly like one a `TerminateJobFlows` did.
    ///
    /// What is queued is bounded ([`MAX_PENDING_INSTANCE_RELEASES`]), and a cluster this pass
    /// had no room for is left exactly as it was — unmarked, so it is still owed and the next
    /// settling queues it rather than losing its capacity to a dropped entry.
    pub fn record_released_cluster_instances(&mut self) {
        let mut room =
            MAX_PENDING_INSTANCE_RELEASES.saturating_sub(self.pending_instance_releases.len());
        if room == 0 {
            ::tracing::warn!(
                "the queue of Amazon EMR cluster capacity waiting to be released in Amazon EC2 \
                 is full at {MAX_PENDING_INSTANCE_RELEASES}; the releases still owed are queued \
                 once it has drained"
            );
            return;
        }
        let mut observed: Vec<InstanceRelease> = Vec::new();
        for cluster in self.clusters.values_mut() {
            if room == 0 {
                break;
            }
            if cluster_state::ACTIVE.contains(&cluster.status.state.as_str()) {
                continue;
            }
            let ec2_instance_ids = cluster.unreleased_ec2_instances();
            if ec2_instance_ids.is_empty() {
                continue;
            }
            room -= 1;
            observed.push(InstanceRelease {
                cluster_id: cluster.id.clone(),
                ec2_instance_ids,
            });
        }
        self.pending_instance_releases.extend(observed);
    }

    /// Take the releases not yet made, oldest first, leaving the queue empty.
    ///
    /// Taking them out under the lock is what stops two concurrent callers from making one
    /// release twice.
    fn take_instance_releases(&mut self) -> Vec<InstanceRelease> {
        ::std::mem::take(&mut self.pending_instance_releases)
    }

    /// Give the mark back to the instances `release` names, because Amazon EC2 did not take
    /// the release.
    ///
    /// The instances are still running, so the release is still OWED: without this, a refused
    /// call — and one that reached no Amazon EC2 at all — would leave the cluster's nodes up
    /// for ever, still members of the security groups the launch named, which is the condition
    /// this concern exists to prevent. The next settling asks again.
    fn restore_instance_release(&mut self, release: &InstanceRelease) {
        let Some(cluster) = self.clusters.get_mut(&release.cluster_id) else {
            return;
        };
        let owed: BTreeSet<&str> = release
            .ec2_instance_ids
            .iter()
            .map(String::as_str)
            .collect();
        for instance in &mut cluster.ec2_instances {
            if owed.contains(instance.ec2_instance_id.as_str()) {
                instance.ec2_release_asked = false;
            }
        }
    }
}

impl ClusterRecord {
    /// The Amazon EC2 instances of this cluster this settling has not asked to terminate yet,
    /// marking them asked.
    ///
    /// The ONE place that mark is set, and it is read by nothing else, so the settling asks
    /// for each instance once and a mark given back
    /// ([`ComAmazonawsEmrElasticmapreduceState::restore_instance_release`]) is a release still
    /// owed. An instance an operation already asked Amazon EC2 to terminate for itself is
    /// asked for again here, which is what a terminate of an instance that is already going
    /// away answers anyway, and what keeps one Amazon EC2 refused from leaving a node up.
    pub fn unreleased_ec2_instances(&mut self) -> Vec<String> {
        let mut ec2_instance_ids: Vec<String> = Vec::new();
        for instance in &mut self.ec2_instances {
            if instance.ec2_release_asked {
                continue;
            }
            instance.ec2_release_asked = true;
            ec2_instance_ids.push(instance.ec2_instance_id.clone());
        }
        ec2_instance_ids
    }
}

/// Release in Amazon EC2 every instance this store's clusters have made due, and leave the
/// queue empty.
///
/// Called with NO guard held: the queue is recorded and taken out in one critical section, so
/// nothing is released twice, and the Amazon EC2 calls run with the guard released — a call
/// into another service is never made while this service's store is locked.
///
/// A call Amazon EC2 refused, and one that reached no Amazon EC2 at all, leaves the release
/// OWED: it is logged and the instances it named are unmarked
/// ([`ComAmazonawsEmrElasticmapreduceState::restore_instance_release`]), so the next settling
/// asks again rather than leaving the cluster's nodes running for ever. The cluster's own
/// lifecycle is this service's to move either way and does not depend on the answer.
pub async fn settle_released_cluster_instances<Eng: Send + Sync + 'static>(
    callback: &smithy_server_runtime::EmbeddedEmulator,
    engine: &Eng,
    region: &str,
) {
    let Some(state) = service_state(engine) else {
        return;
    };
    let releases = {
        let mut store = state.lock();
        store.record_released_cluster_instances();
        store.take_instance_releases()
    };
    if releases.is_empty() {
        return;
    }
    let client = studio_network::ec2_client_over(callback, region);
    for release in releases {
        let answer = client
            .terminate_instances()
            .set_instance_ids(Some(release.ec2_instance_ids.clone()))
            .send()
            .await;
        if let Err(error) = answer {
            ::tracing::debug!(
                error = %::aws_smithy_types::error::display::DisplayErrorContext(&error),
                cluster_id = %release.cluster_id,
                "Amazon EC2 did not terminate the instances this cluster released"
            );
            state.lock().restore_instance_release(&release);
        }
    }
}
