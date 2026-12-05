// SPDX-License-Identifier: CC0-1.0

//! Whether the WORKLOAD IDENTITY a token request names is one the caller's account holds.
//!
//! A workload identity is created through the AgentCore CONTROL plane
//! (`CreateWorkloadIdentity`) and is "unique within your account", so this plane creates
//! none and resolves what a request names against the component that OWNS it — exactly as a
//! runtime call resolves its agent ([`super::agent_runtimes`]) and a browser call its
//! browser ([`super::browser`]).
//!
//! The name is the whole of what a request carries, and a name no identity of this account
//! is held under is a name that is somebody else's or nobody's: AWS tells the caller neither
//! which, so one sentence answers both ([`WORKLOAD_IDENTITY_NOT_THE_CALLERS`]) and it names
//! nothing of the request at all.

use service_com_amazonaws_bedrockagentcorecontrol_amazonbedrockagentcorecontrol as control_plane;

/// How AWS refuses a call made for a workload identity the caller's account does not hold.
///
/// A FIXED sentence with no variable part: it neither echoes the name the request carried nor
/// says whether such an identity exists elsewhere, because either would tell the caller
/// something about an account that is not its own.
pub const WORKLOAD_IDENTITY_NOT_THE_CALLERS: &str =
    "Workload Identity does not belong to caller account";

/// The sentence a call is refused with when the component that owns workload identities
/// cannot be reached, which is this emulator's fault and not the request's.
pub const WORKLOAD_IDENTITY_STORE_UNAVAILABLE: &str =
    "the shared engine does not carry the AgentCore control plane's state";

/// Whether `workload_name` names a workload identity THIS account holds, read off the
/// component that owns workload identities.
///
/// `None` when that component's store could not be reached at all, which a handler answers
/// with a modelled server error rather than by treating the identity as the caller's: an
/// identity nothing holds is not one a token may be minted for.
#[must_use]
pub fn workload_identity_held_by_caller<Eng: Send + Sync + 'static>(
    engine: &Eng,
    workload_name: &str,
) -> Option<bool> {
    let control = control_plane::state::service_state(engine)?;
    let store = control.lock();
    Some(store.workload_identities.contains_key(workload_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::time::SystemTime;

    /// An engine whose control plane holds a workload identity under each name in `names`.
    fn engine_holding(names: &[&str]) -> Arc<::engine::InMemoryEngine> {
        let engine: Arc<::engine::InMemoryEngine> = Arc::new(::engine::InMemoryEngine::new());
        let control = control_plane::state::service_state(&*engine).expect("the control state");
        let mut store = control.lock();
        for name in names {
            let now = SystemTime::now();
            store.workload_identities.insert(
                (*name).to_string(),
                control_plane::state::WorkloadIdentityRecord {
                    name: (*name).to_string(),
                    workload_identity_arn: super::super::workload_identity_arn("us-east-1", name),
                    allowed_resource_oauth2_return_urls: None,
                    tags: std::collections::BTreeMap::new(),
                    created_at: now,
                    updated_at: now,
                },
            );
        }
        drop(store);
        engine
    }

    /// RULE: an identity the account holds is the caller's, and every other name — one no
    /// create ever used, one differing only in case, one that is a prefix of a held name —
    /// is not.
    #[test]
    fn only_a_name_the_account_holds_is_the_callers() {
        let engine = engine_holding(&["demo.agent", "Agent_0.workload-9"]);

        // (case, the name a request carried, whether the account holds it)
        let rows: [(&str, &str, bool); 5] = [
            ("a name the account holds", "demo.agent", true),
            (
                "another name the account holds",
                "Agent_0.workload-9",
                true,
            ),
            ("a name no create ever used", "ghost.agent", false),
            ("a name differing only in case", "DEMO.AGENT", false),
            ("a prefix of a held name", "demo", false),
        ];
        for (case, name, expected) in rows {
            let held = workload_identity_held_by_caller(&*engine, name);
            assert_eq!(
                held,
                Some(expected),
                "case {case:?}: expected Some({expected}), got {held:?}"
            );
        }
    }
}
