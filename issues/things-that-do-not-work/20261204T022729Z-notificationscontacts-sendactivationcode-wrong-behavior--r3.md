Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 5c85a5d0d5addca26527ae2059e171ed4d5e17c0

# The @sensitive activation code is derived from the wall clock by a hand-rolled PRNG, while the same store draws its other unguessable value from the system's randomness

_Filed: 2026-12-04T02:27:29Z_
_Operation: SendActivationCode | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `5c85a5d0d5addca26527ae2059e171ed4d5e17c0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`SendActivationCode` mints the activation code — the `@sensitive` value that is the ONLY thing standing between a caller and activating an email contact it does not control — through `ComAmazonawsNotificationscontactsNotificationscontactsState::draw`, a hand-rolled splitmix64 whose entire seed is `now_nanos() ^ self.id_counter.rotate_left(17)`. The stored code is therefore a deterministic function of the wall-clock nanosecond of the send plus an in-process counter: nothing in it comes from the system's random generator.

The same store, in the same struct, draws its OTHER unguessable value — the page-token secret — from the system's randomness through `service_common::page_tokens::PageTokenKey`, which this crate already depends on and which calls `ring::rand::SystemRandom`. The crate even states the distinction it then fails to make for the code: the key is "Drawn from the system's randomness, not zeroed", and `now_nanos` is documented as "only an id-generator seed" — yet `fresh_activation_code` is handed to that very id generator, so the secret the service must WITHHOLD and the contact id the service HANDS BACK to the caller come out of one function with no distinction between them.

Consequences that follow from the quoted code alone:
* Two stores of this emulator whose sends land on the same nanosecond with the same `id_counter` mint the SAME code; the code is reproducible by anything that can observe or bound the send instant, without ever presenting a guess to the service, so the five-attempt budget (which only bounds ONLINE guesses) does not stand in the way.
* The effective entropy of the code is the entropy of a clock reading, not of the `36^7` code space the `^[a-z0-9]{7}$` token advertises.

No comment, test or doc in the crate justifies drawing the code this way: the only stated reason near `draw` ("Mixed into each generated id and activation code so two calls in the same nanosecond differ") explains the counter, not the use of the clock as the sole entropy source. The fix is to draw the code from the randomness source the crate already reaches through `service_common`, and to leave the public contact id generator alone.

## Evidence

The code is minted by the id generator — `src/state.rs:661-664`:
```
    /// A fresh `^[a-z0-9]{7}$` activation code.
    pub fn fresh_activation_code(&mut self) -> String {
        self.draw(ACTIVATION_CODE_LEN)
    }
```

...whose only entropy is the clock — `src/state.rs:684-694`:
```
    /// `len` characters drawn from [`CONTACT_ID_ALPHABET`].
    fn draw(&mut self, len: usize) -> String {
        self.id_counter = self.id_counter.wrapping_add(1);
        let mut state = now_nanos() ^ self.id_counter.rotate_left(17);
        (0..len)
            .map(|_| {
                let roll = splitmix64(&mut state);
                CONTACT_ID_ALPHABET[(roll % CONTACT_ID_ALPHABET.len() as u64) as usize] as char
            })
            .collect()
    }
```
and `src/state.rs:938-939`: `/// Now, in nanoseconds since the Unix epoch — only an id-generator seed.`
and `src/state.rs:945-947`: `/// SplitMix64: the generator's mixing step, so consecutive seeds do not produce near-identical ids.`

The handler persists exactly that value — `src/ops/send_activation_code.rs:195` and `:210`:
```
        let code = store.fresh_activation_code();
...
        contact.activation_token = Some(crate::state::ActivationToken::issued(code, issued_at));
```

The OTHER side of the same struct, for the crate's other unguessable value — `src/state.rs:600-607`:
```
    /// The secret this store's `nextToken` values are authenticated under, never
    /// reported ([`PageTokenKey`], whose own `Debug` renders nothing of it, so this
    /// struct's derived one reveals nothing either).
    ///
    /// Drawn from the system's randomness, not zeroed: this struct's derived `Default`
    /// is what builds the store, and [`PageTokenKey`]'s own `Default` is its
    /// `new()` — a fresh key per store.
    page_token_key: PageTokenKey,
```
and the helper this crate already depends on (`Cargo.toml:31` `service-common = { path = "../common" }`) — `services/common/src/page_tokens.rs:49-59`:
```
    /// A fresh key from the system's random generator.
    ///
    /// Explicit at the call site rather than hidden behind a `Default`, because what this
    /// answers is new randomness and not a zero value.
    pub fn new() -> Self {
        let mut key = [0_u8; KEY_BYTES];
        ::ring::rand::SystemRandom::new()
            .fill(&mut key)
            .expect("the system random generator fills a page-token key");
        Self(key)
    }
```

That the code is a value the caller must not be able to produce:
* the model marks it `@sensitive` — `smithy_query(query="shape",shape="Token")`: `{"shape_id": "com.amazonaws.notificationscontacts#Token", "type": "string", "length": {"min": 7, "max": 7}, "pattern": "^[a-z0-9]{7}$", "sensitive": true}`;
* the handler relies on that — `src/ops/activate_email_contact.rs:186`: `// submitted code is `@sensitive`, so neither echoes it back.`;
* the crate's own harness states the code is never on the wire — `tests/all/email_contacts.rs:33-34`: `/// store, because the real service only ever delivers it by email.`

Test coverage: `tests/all/activation_code_bounds.rs` drives the code only after reading it out of the store (`issued_code`), and `tests/all/email_contacts.rs` asserts only its shape (`ACTIVATION_CODE_LEN`, the `[a-z0-9]` alphabet) — nothing pins WHERE the bytes come from, so changing the source leaves every response and every existing test unchanged.

## Steps to Reproduce

1. Read `src/state.rs:684-694`: the only entropy in `draw` is `now_nanos() ^ self.id_counter.rotate_left(17)`, fed to the deterministic `splitmix64` of `src/state.rs:945-953`.
2. Read `src/state.rs:661-664` and `src/ops/send_activation_code.rs:195`: the activation code `SendActivationCode` persists is `draw(ACTIVATION_CODE_LEN)` — the same generator `fresh_contact_id` (a value handed back to the caller) uses.
3. Reproduce the code without ever calling the service: for a send known to have happened at nanosecond `t` with store counter `c`, run `splitmix64` over the seed `t ^ c.rotate_left(17)` and map each roll onto `CONTACT_ID_ALPHABET`; the result is byte-for-byte the stored `ActivationToken::code`.
4. Call `PUT /emailcontacts/{arn}/activate/{code}` with that value: it answers 200 and flips the contact to `active`, where the modelled 400/404 is the answer for a code the caller does not hold.
5. Contrast with `src/state.rs:600-607` and `services/common/src/page_tokens.rs:53-58`: the store's other unguessable value is filled by `ring::rand::SystemRandom` through a dependency this crate already has, so the secret path skips a facility the crate already uses.
