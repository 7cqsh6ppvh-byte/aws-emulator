// SPDX-License-Identifier: CC0-1.0

//! The meeting record a create MINTS and PERSISTS, and the tags that create was given —
//! written here once for the two operations that create a meeting.
//!
//! `CreateMeeting` and `CreateMeetingWithAttendees` mint the same resource: a `MeetingId`
//! no meeting holds, a `MeetingArn` DERIVED from it and the Region of the endpoint the
//! call was signed for, the caller's own members stored as supplied, the idempotency
//! record that makes a replay of that operation answer with this meeting, and the
//! create-time tags in the family's shared ARN-keyed directory. The two differ only in
//! which operation's idempotency record is written and in what the call goes on to do with
//! the meeting, so the record itself is built in one place: a second copy of the `Meeting`
//! literal would let one create carry a member the other drops, and a second copy of the
//! tag write would let one create lose the tags it was given.

use super::*;

/// What a create operation supplies for the meeting it mints: every caller-owned member of
/// the stored record, and the create-time tags.
///
/// The server-owned members are NOT here — the id, the ARN and the `MediaPlacement` are
/// this service's to derive, never the request's to carry.
#[derive(Debug)]
pub struct MeetingCreate {
    /// Which operation is creating the meeting, which is whose `ClientRequestToken`
    /// record names it ([`MeetingCreateCall`]).
    pub call: MeetingCreateCall,
    /// The `ClientRequestToken` this create was sent with.
    pub client_request_token: String,
    /// `ExternalMeetingId`, already judged against its documented rules by the caller.
    pub external_meeting_id: String,
    /// `MediaRegion`: the Region the meeting's media is placed in.
    pub media_region: String,
    /// `MeetingHostId`.
    pub meeting_host_id: Option<String>,
    /// `MeetingFeatures` as supplied. NOT filled in with the resolution defaults the model
    /// documents — those are what an ABSENT member MEANS (see [`video_max_resolution`]),
    /// and echoing a configuration the caller never sent would claim the meeting carries
    /// one.
    pub meeting_features: Option<MeetingFeaturesConfiguration>,
    /// `PrimaryMeetingId`, when this meeting replicates another's media.
    pub primary_meeting_id: Option<String>,
    /// `TenantIds` as supplied; a create that named none stores the empty list
    /// ([`tenant_ids`]).
    pub tenant_ids: Option<Vec<String>>,
    /// `NotificationsConfiguration`: the resource targets this meeting's meeting and
    /// attendee events are delivered to.
    pub notifications_configuration: Option<NotificationsConfiguration>,
    /// `MediaPlacementNetworkType` as supplied.
    pub media_placement_network_type: Option<String>,
    /// `Tags`: the tags the meeting is created WITH, written under the meeting's own ARN.
    pub tags: Option<Vec<Tag>>,
}

/// Mint the meeting `request` asks for, store it, record its idempotency marker and write
/// the tags it was created with. Answers the minted `MeetingId`.
///
/// `endpoint_region` is the Region of the ENDPOINT the call was signed for — what the
/// meeting's ARN names, as against the request's own `MediaRegion`, which scopes its media
/// endpoints.
///
/// `store` and `tags` are the two stores a create publishes to, both already locked by the
/// caller and in the one order this crate declares
/// ([`lock_store_and_tag_directory`]): the meeting and the tags it was created with are
/// published as ONE fact, so nothing observes the stored meeting as a resource carrying
/// none of them. The caller must have established that the create may proceed — the
/// identifier rules, the replay and the meeting ceiling are the whole call's to judge
/// before anything is minted.
pub fn create_meeting(
    store: &mut ComAmazonawsChimesdkmeetingsChimemeetingssdkserviceState,
    tags: &mut ::service_common::chime_tags::ChimeTagDirectory,
    endpoint_region: &str,
    request: MeetingCreate,
) -> String {
    let meeting_id = store.mint_meeting_id();
    // Bound once and used both for the record and for the tag directory's key, so a
    // create-time tag can never be written under a different ARN than the one the meeting
    // carries — nor be dropped for want of one.
    let arn = meeting_arn(&meeting_id, endpoint_region);
    let meeting = Meeting {
        // Server-owned: the ARN is DERIVED from the minted id, never taken from the
        // request. `MediaPlacement` is NOT stored: every one of its members is an address
        // a client dials, so it is composed for the request that reads the meeting
        // (`StoredMeeting::announced_meeting`) and names the address that request reached
        // this emulator at.
        media_placement: None,
        meeting_arn: Some(arn.clone()),
        meeting_id: Some(meeting_id.clone()),
        // Caller-owned: stored as supplied, so a reader reports what was asked for.
        meeting_host_id: request.meeting_host_id,
        external_meeting_id: Some(request.external_meeting_id),
        media_region: Some(request.media_region),
        meeting_features: request.meeting_features,
        primary_meeting_id: request.primary_meeting_id,
        // The projection always carries `TenantIds`: a create that named none stores the
        // empty list, so every reader of this meeting reports a list.
        tenant_ids: Some(tenant_ids(request.tenant_ids)),
    };

    store.remember_meeting_create(request.call, &request.client_request_token, &meeting_id);
    store.meetings.insert(
        meeting_id.clone(),
        StoredMeeting {
            meeting,
            attendees: BTreeMap::new(),
            notifications_configuration: request.notifications_configuration,
            media_placement_network_type: request.media_placement_network_type,
            client_request_token: request.client_request_token,
            created_by: request.call,
            // A meeting is created with no transcription running; starting one is a call
            // of its own.
            transcription: None,
        },
    );

    // The pairs go to the family's shared directory, which is the one place any tagging
    // call reads them from. `Tag$Value` may be empty but a tag always has both members, so
    // the pairs are stored exactly as supplied.
    let pairs: Vec<(String, String)> = request
        .tags
        .unwrap_or_default()
        .into_iter()
        .map(|tag| (tag.key, tag.value))
        .collect();
    if !pairs.is_empty() {
        tags.tag(&arn, pairs);
    }

    meeting_id
}
