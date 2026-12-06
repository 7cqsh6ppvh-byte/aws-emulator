// SPDX-License-Identifier: CC0-1.0

//! The multi-Region half of a private CA: what a REPLICA of one is, when one can be made,
//! and what the primary remembers about the replicas it has.
//!
//! "The replica has the same Amazon Resource Name (ARN) as the primary CA, except for the
//! Region, and counts against the CA quota of its Region."
//! (`CreateCertificateAuthorityReplica` docs.) A replica is therefore not a record of a kind
//! of its own: it is a private CA of this service, holding what the primary holds, registered
//! under the primary's ARN re-stated in the replica's Region ([`replica_arn`]) — which is
//! what makes it count against that Region's quota and answer `DescribeCertificateAuthority`
//! there like any other CA. What the PRIMARY keeps is only the Regions it has replicas in,
//! and every replica is reported from its OWN record ([`replicas_of`]), so a Region whose
//! replica is no longer registered drops out of the listing rather than being reported from
//! what the primary remembers: "the response does not include deleted replicas"
//! (`ListCertificateAuthorityReplicas` docs). A replica a deletion withdrew is DELETED even
//! while its record is still there — a deletion only withdraws the CA, and the record it
//! leaves behind is what a restore puts back — so what makes a replica reportable is the
//! record not being deleted ([`reported_replica`]) rather than the record existing.
//!
//! Both replica operations create one through the ONE path here ([`create_replica`]), and
//! state what stopped one from the ONE classification below ([`ReplicaFault`]):
//! `CreateCertificateAuthorityReplica` lifts a fault into the modelled error that names it,
//! and `BatchCreateCertificateAuthorityReplica` into the `FailedReplica` entry of its Region.

use super::*;

// `MultiRegionType` members this slice uses (`ops::types::MULTI_REGION_TYPE_VALUES` is the
// whole enum).
/// The CA whose copies the other Regions hold: "Whether the private CA is the primary
/// (PRIMARY) or a replica (REPLICA) of a multi-Region CA."
/// (`MultiRegionConfiguration$MultiRegionType`.)
pub const MULTI_REGION_PRIMARY: &str = "PRIMARY";
/// A CA created as the copy of a primary in another Region.
pub const MULTI_REGION_REPLICA: &str = "REPLICA";

// `ReplicaFailureReason` members a failed entry of a batch is reported under
// (`ops::types::REPLICA_FAILURE_REASON_VALUES` is the whole enum). Each is the value the
// member's own documentation gives for that outcome.
/// "The Region already has a replica of the CA. You don't need to retry this Region."
pub const REPLICA_FAILURE_CONFLICT: &str = "CONFLICT";
/// "A tag for the replica is not valid. Fix the tag, and then retry the Region."
pub const REPLICA_FAILURE_INVALID_TAG: &str = "INVALID_TAG";
/// "The Region is at its quota for CAs."
pub const REPLICA_FAILURE_LIMIT_EXCEEDED: &str = "LIMIT_EXCEEDED";
/// "An earlier request with the same idempotency token hasn't finished. Retry the Region
/// later."
pub const REPLICA_FAILURE_REQUEST_IN_PROGRESS: &str = "REQUEST_IN_PROGRESS";
/// "The request failed for another reason. For details, see Message."
pub const REPLICA_FAILURE_OTHER: &str = "OTHER";

/// The ARN of the replica of the CA `primary_arn` names that lives in `region`.
///
/// "The replica has the same Amazon Resource Name (ARN) as the primary CA, except for the
/// Region" (`CreateCertificateAuthorityReplica` docs), so the ARN is not minted: it is the
/// primary's with the Region segment replaced. `None` when `primary_arn` names no private CA
/// of this service at all.
pub fn replica_arn(primary_arn: &str, region: &str) -> Option<String> {
    parse_certificate_authority_arn(primary_arn)?;
    let fields: Vec<&str> = primary_arn.split(':').collect();
    let [prefix, partition, service, _region, account, resource] = fields.as_slice() else {
        return None;
    };
    Some(format!(
        "{prefix}:{partition}:{service}:{region}:{account}:{resource}"
    ))
}

/// What Amazon Web Services Private CA answers when a replica is asked for in the Region its
/// primary already lives in: "Specify a Region other than the Region of the primary CA."
/// (`CreateCertificateAuthorityReplicaRequest$ReplicaRegion` docs.)
///
/// Fixed text, naming neither the Region asked for nor the primary's own.
pub const REPLICA_REGION_IS_THE_PRIMARYS_MESSAGE: &str =
    "The replica Region must be a Region other than the Region of the primary CA.";

/// What Amazon Web Services Private CA answers when one request asks for two replicas in the
/// same Region: a CA has at most one replica per Region, so the two entries cannot both be
/// served and the request creates no replica at all.
pub const REPLICA_REGION_REPEATED_MESSAGE: &str =
    "Each replica Region must be specified only once in one request.";

/// What Amazon Web Services Private CA answers when the CA a request about replicas names is
/// itself a replica: "Call this operation in the Region of the primary CA"
/// (`CreateCertificateAuthorityReplica` and `ListCertificateAuthorityReplicas` docs), so the
/// CA such a request names is the PRIMARY of the multi-Region CA.
pub const NOT_THE_PRIMARY_CA_MESSAGE: &str =
    "The certificate authority specified is a replica. Specify the primary CA of the \
     multi-Region CA instead.";

/// What Amazon Web Services Private CA answers when the CA a replication names is not in a
/// status it can be replicated from: a replica is the copy of an ACTIVE CA ("Creates a
/// replica of an ACTIVE multi-Region private certificate authority (CA)",
/// `CreateCertificateAuthorityReplica` docs).
///
/// One sentence about the CA, in the form every state refusal of this service takes
/// ([`ISSUANCE_INVALID_STATE_MESSAGE`], [`DELETE_INVALID_STATE_MESSAGE`]) and carrying no
/// ARN, status name or other value out of the request or the store.
pub const REPLICATE_INVALID_STATE_MESSAGE: &str =
    "The certificate authority is not in a valid state for replication.";

/// What Amazon Web Services Private CA answers when the Region asked for already holds a
/// replica of the CA: "If the Region already has a replica, the operation returns a
/// ConflictException." (`CreateCertificateAuthorityReplica` docs.)
pub const REPLICA_ALREADY_EXISTS_MESSAGE: &str =
    "The Region already has a replica of the certificate authority.";

/// What Amazon Web Services Private CA answers when an earlier request carrying the same
/// idempotency token has not finished: the model's own sentence for
/// `RequestInProgressException`.
pub const REPLICA_REQUEST_IN_PROGRESS_MESSAGE: &str = "Your request is already in progress.";

/// What Amazon Web Services Private CA answers when a Region is at its quota for private
/// CAs, naming the quota that was exceeded ("See the exception message returned to determine
/// the quota that was exceeded", `LimitExceededException`).
pub fn certificate_authority_quota_message() -> String {
    format!(
        "the quota of {MAX_CERTIFICATE_AUTHORITIES} certificate authorities for this account \
         and region has been exceeded"
    )
}

/// Why the private CA `arn` names cannot be the primary of a replication.
///
/// Both replica operations refuse the WHOLE request for one of these and create nothing:
/// none of them is about a Region the request asked for, and "if the request is not valid,
/// for example because the primary CA is not ACTIVE, the operation returns an error and
/// creates no replicas" (`BatchCreateCertificateAuthorityReplica` docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimaryReplicationFault {
    /// No private CA of this service answers to the ARN.
    NotFound,
    /// The CA is itself a replica, so it is not the primary of its multi-Region CA.
    NotPrimary,
    /// The CA is not in a status it can be replicated from.
    NotActive,
}

/// Why the CA `arn` names cannot be replicated ([`PrimaryReplicationFault`]), or `None` when
/// it can be. The store is only read.
pub fn primary_replication_fault(
    state: &ComAmazonawsAcmpcaAcmprivatecaState,
    arn: &str,
) -> Option<PrimaryReplicationFault> {
    let Some(record) = state.certificate_authorities.get(arn) else {
        return Some(PrimaryReplicationFault::NotFound);
    };
    if record.replicated_from.is_some() {
        return Some(PrimaryReplicationFault::NotPrimary);
    }
    if record.status != STATUS_ACTIVE {
        return Some(PrimaryReplicationFault::NotActive);
    }
    None
}

/// Why a replica could not be created in ONE Region, as both replica operations classify it.
///
/// The variants are the per-Region outcomes `ReplicaFailureReason` publishes, so a batch's
/// `FailedReplica` entry and the single operation's modelled error state one fault the same
/// way ([`ReplicaFault::failure_reason`], [`ReplicaFault::message`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplicaFault {
    /// The ARN reaches no private CA to replicate. A caller establishes that it does before
    /// asking for a replica ([`primary_replication_fault`]), so this is the CA having gone
    /// away in the meantime rather than a Region's own fault.
    NoPrimary,
    /// The Region already holds a replica of this CA; the ARN is that replica's.
    Conflict(String),
    /// A tag asked for the replica is not a usable one ([`invalid_tag_reason`]).
    InvalidTag(String),
    /// The Region is at its quota for private CAs.
    LimitExceeded,
    /// An earlier request carrying the same idempotency token has not finished.
    RequestInProgress,
}

impl ReplicaFault {
    /// The `ReplicaFailureReason` a batch reports this fault under.
    pub fn failure_reason(&self) -> &'static str {
        match self {
            Self::NoPrimary => REPLICA_FAILURE_OTHER,
            Self::Conflict(_) => REPLICA_FAILURE_CONFLICT,
            Self::InvalidTag(_) => REPLICA_FAILURE_INVALID_TAG,
            Self::LimitExceeded => REPLICA_FAILURE_LIMIT_EXCEEDED,
            Self::RequestInProgress => REPLICA_FAILURE_REQUEST_IN_PROGRESS,
        }
    }

    /// The sentence this fault is stated with, whichever operation states it.
    pub fn message(&self) -> String {
        match self {
            Self::NoPrimary => CA_NOT_FOUND_MESSAGE.to_string(),
            Self::Conflict(_) => REPLICA_ALREADY_EXISTS_MESSAGE.to_string(),
            Self::InvalidTag(reason) => reason.clone(),
            Self::LimitExceeded => certificate_authority_quota_message(),
            Self::RequestInProgress => REPLICA_REQUEST_IN_PROGRESS_MESSAGE.to_string(),
        }
    }
}

/// Why `region` is not a Region a replica of the CA `primary_arn` names can live in, or
/// `None` when it is.
///
/// A replica lives in a Region of its own: "Specify a Region other than the Region of the
/// primary CA" (`CreateCertificateAuthorityReplicaRequest$ReplicaRegion`).
pub fn replica_region_fault(primary_arn: &str, region: &str) -> Option<&'static str> {
    let primary = parse_certificate_authority_arn(primary_arn)?;
    (primary.region == region).then_some(REPLICA_REGION_IS_THE_PRIMARYS_MESSAGE)
}

/// One replica a request asks for, as the store creates it.
#[derive(Debug, Clone)]
pub struct ReplicaRequest {
    /// The ARN of the primary CA being replicated.
    pub primary_arn: String,
    /// The Region the replica lives in.
    pub region: String,
    /// "The key-value pairs to attach to the replica."
    /// (`CreateCertificateAuthorityReplicaRequest$Tags`.)
    pub tags: Vec<Tag>,
    /// The `IdempotencyToken` the request carried, when it carried one.
    pub token: Option<String>,
}

/// Create the replica `request` asks for, answering the modelled `Replica` it is.
///
/// The ONE path a replica is registered through, so `CreateCertificateAuthorityReplica` and
/// `BatchCreateCertificateAuthorityReplica` cannot disagree about what a replica is, when one
/// already exists, or what a repeated idempotency token answers with. The caller has already
/// established that the CA can be replicated ([`primary_replication_fault`]) and that the
/// Region is one a replica may live in ([`replica_region_fault`]).
///
/// A repeat of a request this CA has already answered under the same token is answered with
/// the replica that call created, read off that replica's own record — so a retry creates
/// nothing and reports the same replica.
pub fn create_replica(
    state: &mut ComAmazonawsAcmpcaAcmprivatecaState,
    request: &ReplicaRequest,
    now: SystemTime,
) -> Result<Replica, ReplicaFault> {
    let Some(arn) = replica_arn(&request.primary_arn, &request.region) else {
        return Err(ReplicaFault::NoPrimary);
    };
    if let Some(reason) = invalid_tag_reason(&request.tags) {
        return Err(ReplicaFault::InvalidTag(reason));
    }

    // @idempotent: a repeat of a request this CA has already answered under this token
    // answers with the replica that call created rather than creating a second one — when
    // that replica is still one to report ([`reported_replica`]). A token whose replica has
    // since been DELETED replays nothing: there is no replica to answer with, and the
    // Region's record is still registered under the ARN, which is the conflict below.
    let replayed = match state.certificate_authorities.get_mut(&request.primary_arn) {
        Some(primary) => replay_idempotent(
            &mut primary.replica_idempotency,
            request.token.as_ref(),
            &request.region,
            now,
        ),
        None => return Err(ReplicaFault::NoPrimary),
    };
    if let Some(replayed) = replayed {
        if let Some(replica) = reported_replica(state, &replayed) {
            return Ok(replica);
        }
    }
    // And a token whose earlier replica is still being created is a request still in
    // progress, whichever Region this one asks for.
    if replica_request_in_progress(state, request, now) {
        return Err(ReplicaFault::RequestInProgress);
    }

    if state.certificate_authorities.contains_key(&arn) {
        return Err(ReplicaFault::Conflict(arn));
    }
    // A replica "counts against the CA quota of its Region"
    // (`CreateCertificateAuthorityReplica` docs), so one is registered only while there is
    // room for another private CA.
    if state.certificate_authorities.len() >= MAX_CERTIFICATE_AUTHORITIES {
        return Err(ReplicaFault::LimitExceeded);
    }

    let record = match state.certificate_authorities.get(&request.primary_arn) {
        Some(primary) => replica_record(primary, &arn, request.tags.clone(), now),
        None => return Err(ReplicaFault::NoPrimary),
    };
    match state.certificate_authorities.get_mut(&request.primary_arn) {
        Some(primary) => {
            primary.replica_regions.push(request.region.clone());
            record_idempotent(
                &mut primary.replica_idempotency,
                request.token.clone(),
                request.region.clone(),
                &arn,
                now,
            );
        }
        None => return Err(ReplicaFault::NoPrimary),
    }
    state.certificate_authorities.insert(arn.clone(), record);
    reported_replica(state, &arn).ok_or(ReplicaFault::NoPrimary)
}

/// Whether an earlier request carrying `request`'s idempotency token on the same CA has not
/// finished: it created a replica in ANOTHER Region that is still `CREATING`.
///
/// "An earlier request with the same idempotency token hasn't finished. Retry the Region
/// later." (`FailedReplica$FailureReason`, the `REQUEST_IN_PROGRESS` value.) A token whose
/// earlier replica has settled is not in progress, and neither is a request carrying no
/// token at all: there is nothing for it to be a retry of.
pub fn replica_request_in_progress(
    state: &ComAmazonawsAcmpcaAcmprivatecaState,
    request: &ReplicaRequest,
    now: SystemTime,
) -> bool {
    let Some(token) = request.token.as_ref() else {
        return false;
    };
    let Some(primary) = state.certificate_authorities.get(&request.primary_arn) else {
        return false;
    };
    let Some(entries) = primary.replica_idempotency.get(token) else {
        return false;
    };
    entries.iter().any(|entry| {
        now < entry.expires_at
            && entry.request != request.region
            && state
                .certificate_authorities
                .get(&entry.arn)
                .is_some_and(|replica| replica.status == STATUS_CREATING)
    })
}

/// The replica of a multi-Region CA that `arn` names, read off its OWN record, or `None` when
/// that ARN reaches no replica to report: no private CA of this service answers to it any
/// more, or the one that does has been DELETED.
///
/// "The response does not include deleted replicas."
/// (`ListCertificateAuthorityReplicas` docs.) A deletion withdraws the CA and leaves its
/// record in place — restorable inside the window the deletion opened, and kept for good when
/// the status it was deleted from opened none ([`UNRESTORABLE_DELETION_STATUSES`]) — so a
/// record that is still there says nothing about the replica still being one. Which is also
/// why no reported replica ever carries `DELETED`: `Replica$Status` declares `CREATING`,
/// `ACTIVE`, `DISABLED` and `FAILED` and nothing else, and the status of a withdrawn replica
/// is not among the values the member publishes. A restore puts the record back into the
/// status it was deleted from, which is a reportable one again.
pub fn reported_replica(
    state: &ComAmazonawsAcmpcaAcmprivatecaState,
    arn: &str,
) -> Option<Replica> {
    let record = state.certificate_authorities.get(arn)?;
    if record.is_deleted() {
        return None;
    }
    let region = parse_certificate_authority_arn(arn)?.region;
    Some(Replica {
        arn: Some(arn.to_string()),
        region: Some(region),
        status: Some(record.status.clone()),
        failure_reason: record.failure_reason.clone(),
    })
}

/// Every replica of the CA `primary_arn` names, in the one order a page of them is cut and
/// resumed in: by Region.
///
/// A CA has at most one replica per Region, so the Region is a stable TOTAL order over the
/// set — which is what makes a cursor cut into the listing exact. Each entry is read off the
/// replica's own record ([`reported_replica`]), so a Region whose replica is no longer
/// registered, or whose replica has been deleted, is left out: "the response does not include
/// deleted replicas" (`ListCertificateAuthorityReplicas` docs).
pub fn replicas_of(
    state: &ComAmazonawsAcmpcaAcmprivatecaState,
    primary_arn: &str,
) -> Vec<Replica> {
    let Some(primary) = state.certificate_authorities.get(primary_arn) else {
        return Vec::new();
    };
    let mut regions: Vec<&str> = primary.replica_regions.iter().map(String::as_str).collect();
    regions.sort_unstable();
    regions.dedup();
    regions
        .into_iter()
        .filter_map(|region| {
            let arn = replica_arn(primary_arn, region)?;
            reported_replica(state, &arn)
        })
        .collect()
}

/// The replica of `primary` to register under `arn`, carrying `tags`.
///
/// A replica is the same certificate authority in another Region, so it holds what the
/// primary holds: the key pair it signs with, the certificate it was activated with and the
/// configuration it was built from. What it does NOT hold is what belongs to the primary as a
/// RESOURCE of its own Region — the certificates it has issued and the serials and CRLs over
/// them, the permissions and the resource-based policy granted on it, the resources associated
/// with it, and its tags: "Amazon Web Services Private CA doesn't copy the tags of the primary
/// CA to the replica" (`CreateCertificateAuthorityReplicaRequest$Tags`).
pub fn replica_record(
    primary: &CertificateAuthorityRecord,
    arn: &str,
    tags: Vec<Tag>,
    now: SystemTime,
) -> CertificateAuthorityRecord {
    CertificateAuthorityRecord {
        arn: arn.to_string(),
        // "A new replica has the status CREATING"
        // (`CreateCertificateAuthorityReplicaResponse$Replica`), and what the clock owes it
        // is the status of the ACTIVE CA it copies.
        status: STATUS_CREATING.to_string(),
        settles_to: STATUS_ACTIVE.to_string(),
        settles_at: now + SETTLE_AFTER,
        created_at: now,
        last_state_change_at: now,
        failure_reason: None,
        replicated_from: Some(primary.arn.clone()),
        // A replica is not the primary of a multi-Region CA, so it holds no replicas itself.
        replica_regions: Vec::new(),
        replica_idempotency: IdempotencyRecords::new(),
        tags,
        certificates: HashMap::new(),
        audit_reports: Vec::new(),
        permissions: Vec::new(),
        associations: Vec::new(),
        resource_policy: None,
        issue_idempotency: IdempotencyRecords::new(),
        next_serial: 1,
        crl_number: 0,
        crl_published_at: None,
        restorable_until: None,
        status_before_deletion: None,
        ..primary.clone()
    }
}
