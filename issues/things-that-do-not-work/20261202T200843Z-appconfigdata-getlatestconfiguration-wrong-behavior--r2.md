Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: e38c76575e8a310f2561f4bd98b123c47f3d6717

# The second token lookup in GetLatestConfiguration skips reclaimed_token_has_expired, so a token whose entry was swept for expiry mid-poll is refused 'Corrupted' instead of 'Expired'

_Filed: 2026-12-02T20:08:43Z_
_Operation: GetLatestConfiguration | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `e38c76575e8a310f2561f4bd98b123c47f3d6717`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

GetLatestConfiguration resolves the presented token TWICE: once in STEP 1 (under the first lock, before the control plane is read) and once in STEP 4 (under the lock the rotation is recorded under, because the control-plane read is done with no guard of this store held). The two lookups do not classify a missing entry the same way.

STEP 1 applies this crate's own rule that the refusal a token earns is a property of the TOKEN and not of what the store still happens to hold: when the entry is gone it asks `state.reclaimed_token_has_expired(&token, now)` and answers the modelled `Expired` problem for a token this store minted whose lifetime has run out, keeping `Corrupted` for a value the service never minted.

STEP 4 answers `Corrupted` unconditionally for a missing entry (`None => return Err(bad_configuration_token("Corrupted"))`). It never calls the helper, although `reclaimed_tokens` — the whole mechanism that exists so a reclaimed entry does not change its token's verdict — is reachable from exactly the same `&mut` guard it already holds.

The window STEP 4 exists for is precisely the window in which the entry can be swept: the comment above it says the control plane was read with no guard held "so the entry could have reached its expiry in between", and `store_session` -> `reclaim_sessions(now)` — run by ANY concurrent `StartConfigurationSession` or by any other session's served poll — deletes every entry in the whole map whose expiry has passed and remembers its expiry in `reclaimed_tokens`. If that sweep lands inside the window, the poll that is already in flight on the now-expired token is answered `Corrupted` / "Token not valid" instead of `Expired` / "Token expired", which is the verdict the SAME token earns from STEP 1 one moment earlier or later. A client branches on that discriminator (restart the session on `Expired`; the token text is wrong on `Corrupted`).

This is the same defect class the already-fixed sweep issue (20261126T092419Z) established the rule and the helper for; the fix landed on the STEP 1 lookup only, leaving the STEP 4 lookup on the old behaviour. An entry evicted at the store's cap while its lifetime was still running is a different case and the helper answers it correctly too (`false` -> `Corrupted`), so calling the helper on both paths changes no other verdict.

## Evidence

PATH THAT APPLIES THE RULE — services/service-com-amazonaws-appconfigdata-appconfigdata/src/ops/get_latest_configuration.rs:375-386:
```
            // The token is opaque, so one this store cannot recognise carries no session
            // and cannot be understood: `Corrupted`. A token it DID mint whose lifetime
            // has run out is the other verdict even once the entry it resolved to has
            // been reclaimed — which problem a refusal names is a property of the token,
            // not of what the store still happens to hold
            // (`crate::state::ComAmazonawsAppconfigdataAppconfigdataState::reclaimed_token_has_expired`).
            let Some(session) = state.session(&token).cloned() else {
                if state.reclaimed_token_has_expired(&token, now) {
                    return Err(bad_configuration_token("Expired"));
                }
                return Err(bad_configuration_token("Corrupted"));
            };
```

SIBLING PATH THAT SKIPS IT — src/ops/get_latest_configuration.rs:528-540 (same file, same handler, same `&mut` guard):
```
        // The token is re-checked under the lock the poll is recorded under: the control
        // plane was read with no guard held, so the entry could have reached its expiry in
        // between.
        let next_poll_configuration_token = {
            let mut state = state.lock();
            match state.session(&token) {
                None => return Err(bad_configuration_token("Corrupted")),
                Some(current) => {
                    if let Some(expired) = expiry_refusal(current, now) {
                        return Err(expired);
                    }
                }
            }
```

THE RULE THE SKIPPED HELPER EXISTS FOR — src/state.rs:100-108:
```
/// WHICH problem a refused token is given is a property of the TOKEN — a token this
/// service minted whose lifetime has run out can no longer be used, and only a token
/// the service cannot recognise at all is not understood — so dropping an entry must
/// not change the verdict its token earns. The store therefore keeps the expiry of the
/// entries it has reclaimed, long after the entries themselves are gone.
pub const MAX_RECLAIMED_TOKENS: usize = 16_384;
```
and the helper itself, src/state.rs:567-581:
```
    /// Whether `token` is one this store MINTED whose own lifetime had run out by `now`,
    /// although the entry it resolved to is no longer held.
    ...
    pub fn reclaimed_token_has_expired(&self, token: &str, now: SystemTime) -> bool {
        self.reclaimed_tokens
            .get(token)
            .is_some_and(|expires_at| now >= *expires_at)
    }
```

THE WRITER THAT MAKES THE WINDOW REACHABLE — src/state.rs:551-559 and :614-622 (any concurrent mint or served poll sweeps the WHOLE map):
```
    pub fn store_session(&mut self, mut session: Session, now: SystemTime) -> String {
        self.reclaim_sessions(now);
```
```
    fn reclaim_sessions(&mut self, now: SystemTime) {
        let mut reclaimed: Vec<(String, SystemTime)> = Vec::new();
        self.sessions.retain(|token, session| {
            let usable = now < session.expires_at;
            if !usable {
                reclaimed.push((token.clone(), session.expires_at));
            }
            usable
        });
```

WHY THE DISCRIMINATOR MATTERS, in this crate's own words — src/ops/get_latest_configuration.rs:212-221:
```
/// The sentences are the service's OWN fixed text, not prose of the emulator's, and
/// carry nothing from the request: WHICH problem applies is what a client branches on,
/// and it travels in `Details.InvalidParameters[…].Problem` rather than in the
/// sentence.
const TOKEN_PROBLEM_MESSAGES: &[(&str, &str)] = &[
    ("Corrupted", "Token not valid"),
    ("Expired", "Token expired"),
```

TEST COVERAGE — the suite pins the two verdicts only through the STEP 1 lookup: tests/all/token_validation_and_lifetime.rs sets the expiry and then polls (`set_expiry(&emulator, &initial, SystemTime::now()); let expired = emulator.get_latest_configuration(&initial).await;`), so the entry is still present or already reclaimed BEFORE the poll starts and STEP 1 answers. No test reclaims an entry while a poll of that token is in flight, so the STEP 4 branch is unexercised.

## Steps to Reproduce

1. Boot the emulator with AppConfigData and the AppConfig control plane on one shared engine (as tests/all/configuration_session_poll.rs::Emulator does).
2. Through AppConfig: create an application, an environment and a hosted configuration profile, write a hosted configuration version and deploy it until GetDeployment reports COMPLETE.
3. StartConfigurationSession over that triple -> InitialConfigurationToken T.
4. Arrange the interleaving the STEP 4 re-check exists for: begin GetLatestConfiguration(configuration_token=T) and, while that poll is between its first lock release (src/ops/get_latest_configuration.rs:426) and its second lock acquisition (:532) — i.e. while `crate::state::served_configuration` is reading the control plane with no guard of the session store held — (a) move T's entry past its expiry (`state.lock().sessions.get_mut(T).expires_at = SystemTime::now()`, as tests/all/token_validation_and_lifetime.rs::set_expiry does) and (b) make any call that stores a session (a second StartConfigurationSession, or a served poll of any other live session), which runs store_session -> reclaim_sessions and deletes T's entry while remembering its expiry in `reclaimed_tokens`.
5. Observed: the in-flight poll reaches src/ops/get_latest_configuration.rs:533-534, finds no entry for T and answers 400 BadRequestException with Message "Token not valid" and Details.InvalidParameters.ConfigurationToken.Problem == "Corrupted".
6. Expected, per src/state.rs:100-108 and the sibling lookup at src/ops/get_latest_configuration.rs:381-386: 400 BadRequestException with Message "Token expired" and Problem == "Expired", because T is a token this store minted whose lifetime has run out — the verdict the identical token earns if the same poll is issued one moment later (STEP 1 consults reclaimed_token_has_expired).
7. Control that must keep passing: an entry given up at the MAX_SESSIONS cap while its lifetime is still running has no reclaimed expiry in the past, so reclaimed_token_has_expired answers false and the verdict stays "Corrupted" on both paths.
