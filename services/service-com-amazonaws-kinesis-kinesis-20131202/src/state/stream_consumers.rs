// SPDX-License-Identifier: CC0-1.0

//! The enhanced fan-out CONSUMERS registered with one stream: the lookups every consumer
//! operation reads them by, the order a listing reports them in, and the registration and
//! removal that write them.
//!
//! "For a given Kinesis data stream, each consumer must have a unique name"
//! (`RegisterStreamConsumerInput$ConsumerName`), so a consumer lives inside the stream it is
//! registered with and is gone with it — which is why these are members of [`super::Stream`]
//! rather than a store of their own.

use super::*;

impl Stream {
    /// The consumer the stream carries under `name`, if any: a consumer name is unique
    /// inside ONE stream ("For a given Kinesis data stream, each consumer must have a
    /// unique name", `RegisterStreamConsumerInput$ConsumerName`).
    pub fn consumer(&self, name: &str) -> Option<&ConsumerRecord> {
        self.consumers.iter().find(|consumer| consumer.name == name)
    }

    /// The consumer the stream carries under `arn`, if any.
    pub fn consumer_by_arn(&self, arn: &str) -> Option<&ConsumerRecord> {
        self.consumers.iter().find(|consumer| consumer.arn == arn)
    }

    /// [`Self::consumer_by_arn`] for a caller that WRITES the record it finds — the lookup a
    /// resource-policy write makes, so the consumer a write attaches a policy to is the one a
    /// read of that policy reports.
    pub fn consumer_by_arn_mut(&mut self, arn: &str) -> Option<&mut ConsumerRecord> {
        self.consumers
            .iter_mut()
            .find(|consumer| consumer.arn == arn)
    }

    /// Every consumer registered with the stream, ordered by name.
    ///
    /// A listing of them is paged by an opaque cursor that names the consumer the next page
    /// starts at ([`ConsumerPageToken`]), so the consumers a read reports need ONE total
    /// order that every page agrees on, and a consumer's name is unique inside its stream:
    /// the order is by name, whatever order the registrations arrived in.
    pub fn consumers_ordered(&self) -> Vec<&ConsumerRecord> {
        let mut consumers: Vec<&ConsumerRecord> = self.consumers.iter().collect();
        consumers.sort_by(|left, right| left.name.cmp(&right.name));
        consumers
    }

    /// How many of the stream's consumers are still in `CREATING` at `now`, which is what
    /// [`MAX_CONSUMERS_CREATING`] bounds.
    pub fn consumers_creating(&self, now: SystemTime) -> usize {
        self.consumers
            .iter()
            .filter(|consumer| consumer.status(now) == CONSUMER_CREATING)
            .count()
    }

    /// How many consumers are registered with the stream, which is what
    /// `StreamDescriptionSummary$ConsumerCount` reports.
    pub fn consumer_count(&self) -> i32 {
        i32::try_from(self.consumers.len()).unwrap_or(i32::MAX)
    }

    /// Register a consumer named `name` with the stream at `at` and answer the record that
    /// was stored. The caller has already refused a name the stream carries and a
    /// registration past the documented ceilings, so this only writes.
    pub fn register_consumer(
        &mut self,
        name: &str,
        at: SystemTime,
        tags: HashMap<String, String>,
    ) -> ConsumerRecord {
        let consumer = ConsumerRecord::registered_at(&self.arn, name, at, tags);
        self.consumers.push(consumer.clone());
        consumer
    }

    /// Take the consumer the stream carries under `name` off it, answering the record that
    /// was stored, or `None` when the stream carries no consumer under that name.
    ///
    /// The consumer stops being registered with the stream, so nothing of it is read any
    /// more: the name it held is free for another registration, and a registration under it
    /// mints a NEW consumer rather than reviving this one — "If you delete a consumer and
    /// then create a new one with the same name, it won't have the same ARN"
    /// ([`consumer_arn`]). The consumers left keep their registration order.
    pub fn remove_consumer(&mut self, name: &str) -> Option<ConsumerRecord> {
        let position = self
            .consumers
            .iter()
            .position(|consumer| consumer.name == name)?;
        Some(self.consumers.remove(position))
    }
}
