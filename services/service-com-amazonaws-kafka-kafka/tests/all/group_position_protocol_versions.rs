// SPDX-License-Identifier: CC0-1.0

//! The VERSIONS of the coordinator APIs a consuming client drives, and the one position
//! each of them reads and writes.
//!
//! RULE under test: a cluster's brokers serve every version of these APIs that the Apache
//! Kafka protocol DEFINES — the whole range of each API's own message definitions — and
//! answer each one in that version's own form. A client does not always negotiate the
//! version it sends: every Kafka client lets its caller state the broker release it is
//! talking to, and a client told one sends, for each API, the newest version that release
//! defines without reading the broker's advertisement at all. A version a broker does not
//! serve costs that client the connection and carries no error code (which is what Apache
//! Kafka does with one), so a consumer one version above a broker's ceiling reconnects to
//! its coordinator without end instead of committing or resuming its position.
//!
//! The position itself is ONE stored reading: an offset committed at any served version is
//! the offset every served version reports, in whichever envelope that version carries —
//! the request's own members up to `OffsetFetch` version 7, and the per-group list from
//! version 8 on, where one request asks about more than one group.
//!
//! The rows span what the rule generalises over: WHICH version of the commit and of the
//! fetch the client sends (every version the protocol defines for each, the oldest and the
//! newest included), which ENVELOPE that version carries its groups in, and HOW MANY groups
//! one fetch asks about.
//!
//! Every assertion goes over a real socket the core opened for the cluster, dialled at the
//! address `GetBootstrapBrokers` published.

use ::kafka_protocol::messages::{
    offset_commit_request::{OffsetCommitRequestPartition, OffsetCommitRequestTopic},
    offset_fetch_request::{OffsetFetchRequestGroup, OffsetFetchRequestTopic,
        OffsetFetchRequestTopics},
    ApiKey, GroupId, OffsetCommitRequest, OffsetCommitResponse, OffsetFetchRequest,
    OffsetFetchResponse, TopicName,
};
use ::kafka_protocol::protocol::{Message, StrBytes};
use serde_json::json;
use service_com_amazonaws_kafka_kafka::state::broker_plane::groups::GROUP_LIST_OFFSET_FETCH;

use crate::broker_data_plane::Client;
use crate::kafka_harness::{pct, ClusterRequest, Emulator};

/// The topic whose position the rows below commit and read, and the groups they hold it
/// in: a client that stores its offsets in a group without joining it, which is what the
/// coordinator admits while no member holds the group.
const TOPIC: &str = "positions";
const GROUP: &str = "position-readers";
const SECOND_GROUP: &str = "position-auditors";

/// The partition every row commits, and the generation and member a client that joined no
/// group quotes (Apache Kafka's `OffsetCommit`: `-1` and no member id).
const PARTITION: i32 = 0;
const NO_GENERATION: i32 = -1;
const NO_MEMBER: &str = "";

/// What `OffsetFetch` reports for a partition no group has committed (Apache Kafka's
/// `OffsetFetch`).
const NO_COMMITTED_OFFSET: i64 = -1;

/// The versions of one API both its request and its response are defined for: the API's
/// own message definitions ([`Message::VERSIONS`]), which are the versions a client of any
/// Apache Kafka release may send for it.
fn defined<Request: Message, Response: Message>() -> std::ops::RangeInclusive<i16> {
    let min = Request::VERSIONS.min.max(Response::VERSIONS.min);
    let max = Request::VERSIONS.max.min(Response::VERSIONS.max);
    min..=max
}

/// RULE: every version the protocol defines for `OffsetCommit` and for `OffsetFetch` is
/// served, is advertised so a negotiating client can pick it, and reads and writes the one
/// position the group holds.
#[tokio::test]
async fn every_defined_version_of_the_position_apis_is_served_over_one_stored_position() {
    let case = "a group whose position is committed at every version";
    let emulator = Emulator::new();
    let cluster = emulator
        .create_ok(&ClusterRequest {
            client_broker: Some("PLAINTEXT"),
            ..ClusterRequest::named("position-versions")
        })
        .await;
    let authority = emulator
        .published_bootstrap(&cluster, "bootstrapBrokerString", case)
        .await;
    given_topic(&emulator, &cluster, TOPIC).await;

    // The table as the BROKER states it: what a client that negotiates picks from.
    let mut negotiating = Client::plaintext(case, &authority).await;
    let advertised = negotiating.api_versions(case).await;
    let range = |key: ApiKey| {
        advertised
            .api_keys
            .iter()
            .find(|api| api.api_key == key as i16)
            .map(|api| (api.min_version, api.max_version))
    };

    let commits = defined::<OffsetCommitRequest, OffsetCommitResponse>();
    let fetches = defined::<OffsetFetchRequest, OffsetFetchResponse>();
    let newest_fetch = *fetches.end();

    // Every version of the commit, each storing a position of its own: the version is the
    // only thing that differs between the rows, so a version the broker drops instead of
    // answering is the row that fails.
    let mut last_committed = NO_COMMITTED_OFFSET;
    for version in commits.clone() {
        let row = format!("{case} / OffsetCommit v{version}");
        assert_eq!(
            range(ApiKey::OffsetCommit).map(|(min, max)| (min <= version, version <= max)),
            Some((true, true)),
            "case {row:?}: the broker must advertise the version so a negotiating client \
             can pick it, it advertises {:?}",
            range(ApiKey::OffsetCommit)
        );
        let offset = i64::from(100 + version);
        let mut client = Client::plaintext(&row, &authority).await;
        client.api_versions(&row).await;
        let committed = commit(&mut client, &row, version, GROUP, offset).await;
        assert_eq!(
            partition_errors(&committed),
            vec![0],
            "case {row:?}: the commit must be stored, got {:?}",
            partition_errors(&committed)
        );
        let read = fetched_offset(&mut client, &row, newest_fetch, GROUP).await;
        assert_eq!(
            read, offset,
            "case {row:?}: the position the commit stored must be the one the group holds, \
             expected {offset}, got {read}"
        );
        last_committed = offset;
    }

    // And every version of the fetch reads that same position back, in whichever envelope
    // it carries.
    for version in fetches {
        let row = format!("{case} / OffsetFetch v{version}");
        assert_eq!(
            range(ApiKey::OffsetFetch).map(|(min, max)| (min <= version, version <= max)),
            Some((true, true)),
            "case {row:?}: the broker must advertise the version so a negotiating client \
             can pick it, it advertises {:?}",
            range(ApiKey::OffsetFetch)
        );
        let mut client = Client::plaintext(&row, &authority).await;
        client.api_versions(&row).await;
        let read = fetched_offset(&mut client, &row, version, GROUP).await;
        assert_eq!(
            read, last_committed,
            "case {row:?}: every version must report the position the group holds, expected \
             {last_committed}, got {read}"
        );
    }
}

/// RULE: from [`GROUP_LIST_OFFSET_FETCH`] on, one `OffsetFetch` asks about MORE THAN ONE
/// group and each of them is answered with its own position — the envelope is a list
/// because the request is, so a client that asks about two groups reads two answers rather
/// than one group's position twice.
#[tokio::test]
async fn one_offset_fetch_answers_every_group_it_names() {
    let case = "two groups in one fetch";
    let emulator = Emulator::new();
    let cluster = emulator
        .create_ok(&ClusterRequest {
            client_broker: Some("PLAINTEXT"),
            ..ClusterRequest::named("position-groups")
        })
        .await;
    let authority = emulator
        .published_bootstrap(&cluster, "bootstrapBrokerString", case)
        .await;
    given_topic(&emulator, &cluster, TOPIC).await;

    let newest_commit = *defined::<OffsetCommitRequest, OffsetCommitResponse>().end();
    let newest_fetch = *defined::<OffsetFetchRequest, OffsetFetchResponse>().end();
    assert!(
        newest_fetch >= GROUP_LIST_OFFSET_FETCH,
        "case {case:?}: this suite's rule is about the per-group form, and the protocol's \
         newest defined OffsetFetch is v{newest_fetch}"
    );

    let mut client = Client::plaintext(case, &authority).await;
    client.api_versions(case).await;
    // One group holds a position; the second holds one of its own; a third was never
    // committed in at all, so its answer is the protocol's "no committed offset".
    commit(&mut client, case, newest_commit, GROUP, 7).await;
    commit(&mut client, case, newest_commit, SECOND_GROUP, 11).await;
    let unknown = "position-strangers";

    let answered: OffsetFetchResponse = client
        .call(
            case,
            ApiKey::OffsetFetch,
            newest_fetch,
            &OffsetFetchRequest::default().with_groups(
                [GROUP, SECOND_GROUP, unknown]
                    .iter()
                    .map(|group| {
                        OffsetFetchRequestGroup::default()
                            .with_group_id(GroupId(StrBytes::from_string(group.to_string())))
                            .with_topics(Some(vec![OffsetFetchRequestTopics::default()
                                .with_name(TopicName(StrBytes::from_static_str(TOPIC)))
                                .with_partition_indexes(vec![PARTITION])]))
                    })
                    .collect(),
            ),
        )
        .await;
    let reported: Vec<(String, i64)> = answered
        .groups
        .iter()
        .map(|group| {
            let offset = group
                .topics
                .first()
                .and_then(|topic| topic.partitions.first())
                .map(|partition| partition.committed_offset)
                .unwrap_or_default();
            (group.group_id.0.to_string(), offset)
        })
        .collect();
    assert_eq!(
        reported,
        vec![
            (GROUP.to_string(), 7),
            (SECOND_GROUP.to_string(), 11),
            (unknown.to_string(), NO_COMMITTED_OFFSET),
        ],
        "case {case:?}: each group the request named must be answered with its own \
         position, got {reported:?}"
    );
}

/// `OffsetCommit` of one partition at `offset`, at one version of the API, from a client
/// that joined no group.
async fn commit(
    client: &mut Client,
    case: &str,
    version: i16,
    group: &str,
    offset: i64,
) -> OffsetCommitResponse {
    client
        .call(
            case,
            ApiKey::OffsetCommit,
            version,
            &OffsetCommitRequest::default()
                .with_group_id(GroupId(StrBytes::from_string(group.to_string())))
                .with_generation_id_or_member_epoch(NO_GENERATION)
                .with_member_id(StrBytes::from_static_str(NO_MEMBER))
                .with_topics(vec![OffsetCommitRequestTopic::default()
                    .with_name(TopicName(StrBytes::from_static_str(TOPIC)))
                    .with_partitions(vec![OffsetCommitRequestPartition::default()
                        .with_partition_index(PARTITION)
                        .with_committed_offset(offset)])]),
        )
        .await
}

/// The error code each partition of a commit was answered with.
fn partition_errors(answered: &OffsetCommitResponse) -> Vec<i16> {
    answered
        .topics
        .iter()
        .flat_map(|topic| topic.partitions.iter().map(|partition| partition.error_code))
        .collect()
}

/// The offset the group has committed for the topic's one partition, read at one version
/// of `OffsetFetch` — asked for, and read back out of, whichever envelope that version
/// carries its groups in.
async fn fetched_offset(client: &mut Client, case: &str, version: i16, group: &str) -> i64 {
    let group_id = GroupId(StrBytes::from_string(group.to_string()));
    let request = match version >= GROUP_LIST_OFFSET_FETCH {
        true => OffsetFetchRequest::default().with_groups(vec![
            OffsetFetchRequestGroup::default()
                .with_group_id(group_id)
                .with_topics(Some(vec![OffsetFetchRequestTopics::default()
                    .with_name(TopicName(StrBytes::from_static_str(TOPIC)))
                    .with_partition_indexes(vec![PARTITION])])),
        ]),
        false => OffsetFetchRequest::default()
            .with_group_id(group_id)
            .with_topics(Some(vec![OffsetFetchRequestTopic::default()
                .with_name(TopicName(StrBytes::from_static_str(TOPIC)))
                .with_partition_indexes(vec![PARTITION])])),
    };
    let answered: OffsetFetchResponse = client
        .call(case, ApiKey::OffsetFetch, version, &request)
        .await;
    let reported = match version >= GROUP_LIST_OFFSET_FETCH {
        true => answered
            .groups
            .first()
            .and_then(|group| group.topics.first())
            .and_then(|topic| topic.partitions.first())
            .map(|partition| partition.committed_offset),
        false => answered
            .topics
            .first()
            .and_then(|topic| topic.partitions.first())
            .map(|partition| partition.committed_offset),
    };
    reported.unwrap_or_else(|| {
        panic!("case {case:?}: OffsetFetch v{version} reported no partition for {group}")
    })
}

/// A topic of the cluster whose records this suite's positions are into.
async fn given_topic(emulator: &Emulator, cluster: &str, name: &str) {
    let reply = emulator
        .call(
            "POST",
            &format!("/v1/clusters/{}/topics", pct(cluster)),
            Some(json!({
                "topicName": name,
                "partitionCount": 1,
                "replicationFactor": 1,
            })),
        )
        .await;
    assert_eq!(
        reply.status, 200,
        "the topic {name} must be created, got {} {}",
        reply.status,
        reply.error_message()
    );
}
