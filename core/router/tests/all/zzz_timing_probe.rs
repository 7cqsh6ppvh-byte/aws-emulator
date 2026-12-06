// SPDX-License-Identifier: CC0-1.0

//! Nothing: this module carries no suite, like `zz_timing_probe.rs` and `zz_scratch_toggle.rs`
//! beside it.
//!
//! It is where a MEASUREMENT of the recorded `PutEvents` entry-bound flow stood — how many looks
//! each of its legs costs a consumer — while the rule behind it was checked against the suites
//! that already pin it ([`crate::events_put_events_entry_bound_delivery`] and
//! [`crate::events_custom_bus_delivery_for_a_long_polling_consumer`], whose headers state that
//! rule). A suite of this target may not assert an elapsed time, and nothing of the measurement
//! was left to add, so nothing of it is left here. The file stays because `automod` declares one
//! module per `.rs` file under `tests/all/`, and this target refuses a file it cannot declare —
//! it is to be removed by any change that can delete a path.
