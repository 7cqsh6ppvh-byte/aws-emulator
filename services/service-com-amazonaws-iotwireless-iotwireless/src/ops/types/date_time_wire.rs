// SPDX-License-Identifier: CC0-1.0

//! Which timestamp members of this model declare the `date-time` form.
//!
//! # The rule
//!
//! A timestamp member whose model declares `@timestampFormat("date-time")` is read from,
//! and written to, this service's restJson1 wire as an RFC 3339 / ISO 8601 date-time
//! STRING, never as the epoch-seconds NUMBER the protocol defaults to. The correction
//! itself is NOT here: the workspace owns it once, at the protocol seam, in
//! [`service_common::date_time_json`], which `src/service.rs` takes through
//! `Service::override_protocol`.
//!
//! # Why this model needs the SELECTIVE form
//!
//! This model declares BOTH forms: four of its timestamp shapes declare `date-time`
//! (`smithy_query(query="shape", shape="SessionStartTimeTimestamp,StartTime,CreationTime,
//! LastUpdateTime")` reports `"timestampFormat": "date-time"` on each), while its other
//! timestamp members declare none at all (`CreatedAt`, `CreationDate` and the metric-query
//! instants) and so keep the protocol's own epoch-seconds form. So the protocol is built
//! with `DateTimeRestJson::for_members([`DATE_TIME_MEMBERS`])` rather than over every
//! format-less member.
//!
//! The list is a transcription of the model, so it is not trusted: the suite re-derives it
//! from `smithy-model/com-amazonaws-iotwireless-iotwireless.json` and fails if a member the
//! model declares `date-time` on is missing from it, or if a member it declares another
//! form on is named here
//! (`tests/all/multicast_group_lifecycle.rs::the_service_names_exactly_the_date_time_members_its_model_declares`).

/// Every member of this model that declares `@timestampFormat("date-time")`, by the
/// absolute member id its generated member schema carries (`"<namespace>#<Shape>$<member>"`).
///
/// Six members over four timestamp shapes: the multicast session's start time (carried on
/// `StartMulticastGroupSession`'s input and `GetMulticastGroupSession`'s output), the FUOTA
/// task's start time on the way in and on the way out, and the wireless-device import
/// task's creation and per-device update instants.
pub const DATE_TIME_MEMBERS: &[&str] = &[
    "com.amazonaws.iotwireless#GetWirelessDeviceImportTaskResponse$CreationTime",
    "com.amazonaws.iotwireless#ImportedSidewalkDevice$LastUpdateTime",
    "com.amazonaws.iotwireless#LoRaWANFuotaTaskGetInfo$StartTime",
    "com.amazonaws.iotwireless#LoRaWANMulticastSession$SessionStartTime",
    "com.amazonaws.iotwireless#LoRaWANStartFuotaTask$StartTime",
    "com.amazonaws.iotwireless#WirelessDeviceImportTask$CreationTime",
];
