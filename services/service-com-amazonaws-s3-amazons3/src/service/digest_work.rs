// SPDX-License-Identifier: CC0-1.0

//! Where the long digests of this service run.
//!
//! A write of an object's bytes digests all of them: the entity tag over them, and the
//! checksum the object carries. A server-side copy makes those bytes as many as the ceilings
//! allow — the largest source one copy may read, and the largest object one completion may
//! assemble — because such a copy shares the bytes it copies instead of duplicating them
//! ([`crate::state::StoredBytes`]), so the pass is work this process does while nothing of
//! the request is waiting on I/O.
//!
//! That pass must not be taken on the thread the asynchronous runtime is serving other
//! requests on: while it runs, a timeout, a cancellation and a shutdown signal have nowhere
//! to land. [`off_the_worker`] is where it is taken instead.

/// Run `digest` where a long pass over bytes belongs: off the runtime's own worker.
///
/// On a MULTI-THREADED runtime — which is what serves this emulator — the pass is taken
/// through `tokio::task::block_in_place`, which hands this worker's other tasks to another
/// thread first, so the runtime goes on polling them, timing requests out and answering a
/// shutdown while the pass runs. Anywhere else (a single-threaded runtime, or no runtime at
/// all, which is how this service's own suites drive it) there is no other worker to hand
/// them to and the pass is simply taken here: `block_in_place` is not a thing such a runtime
/// can do, and asking it to would panic.
///
/// ONE place for the rule, so every long digest of this service is taken the same way.
pub fn off_the_worker<T>(digest: impl FnOnce() -> T) -> T {
    match ::tokio::runtime::Handle::try_current().map(|handle| handle.runtime_flavor()) {
        Ok(::tokio::runtime::RuntimeFlavor::MultiThread) => {
            ::tokio::task::block_in_place(digest)
        }
        _ => digest(),
    }
}
