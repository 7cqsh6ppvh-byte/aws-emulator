// SPDX-License-Identifier: CC0-1.0

//! The answer of a RESPONSE-STREAMING run, handed over WHILE THE RUN IS STILL GOING: from the
//! handler that writes it to the address that writes it to the client's connection.
//!
//! # The rule
//!
//! "RESPONSE_STREAM – Your function streams payload results as they become available"
//! (`InvokeMode`): the bytes of such an answer become available as the handler WRITES them, so
//! each write reaches the client when it happens rather than when the invocation ends. That is
//! the whole point of the mode — a client can start consuming, and a long-running handler can
//! beat an idle timeout, before the handler has finished — and it is what makes the mode
//! observably different from `BUFFERED`, whose "invocation results are available when the
//! payload is complete".
//!
//! # Why the handover is a register
//!
//! A function URL is served over the in-process transport this emulator reaches itself over
//! ([`super::function_url_endpoint`]), and that transport carries one WHOLE response: the
//! request goes out, the plane answers, and the answer's body is bytes the hop already holds.
//! So the bytes of a live answer cannot travel on the hop that asks for it — they are not
//! written yet when its answer would have to be framed.
//!
//! They travel BESIDE it instead. The address about to write the answer to a client OFFERS to
//! deliver it live ([`offered`]) and names that offer on the leg it hands over, under a
//! reserved header of this emulator's own ([`LIVE_ANSWER_HEADER`]); the plane serving that leg
//! CLAIMS the offer ([`claimed`]) and hands the run's writes over as they happen
//! ([`LiveAnswer`]), while still answering the hop with the same whole response every other
//! caller of the plane reads. One register of the offers in flight ([`awaited`]) is what lets
//! the two halves of one request find each other inside this process; the id is this
//! emulator's own and nothing a caller can name, because an address mints it per request and
//! takes it off the register as soon as the request is answered.
//!
//! An answer nobody offered to deliver live is not handed over at all: the plane's own whole
//! response is what every such caller reads, so a call that reads one answer afterwards —
//! every in-process caller of the plane — sees exactly what it saw before.
//!
//! # What goes over the handover
//!
//! The HEAD first, then the bytes ([`Delivered`]). What the head says depends on the handler's
//! own ANNOUNCEMENT — `awslambda.HttpResponseStream.from(stream, metadata)` writes the
//! metadata document and the eight NUL bytes that end it ahead of the first byte of the body —
//! so an answer whose bytes so far could still BE that announcement is held until they decide,
//! and the head is read off them by the one reading of such an answer this crate has
//! ([`crate::service::function_url::event::mapped_stream`]). Everything after the
//! announcement, and every byte of an answer that announced nothing, is handed over as it is
//! written.
//!
//! Deciding that costs each byte ONE look: an announcement is a JSON object, so the first
//! non-blank byte an answer writes settles whether one can still be coming
//! ([`can_still_announce`]); the eight bytes that end it are looked for in the bytes that just
//! arrived; the document itself is read once, where those eight bytes are found; and only
//! [`MAX_ANNOUNCEMENT_BYTES`] may be held while the head is undecided, past which the answer
//! is delivered as the one that announced nothing it is. So the work of deciding is the length
//! of the answer and not the square of it, however many writes a handler makes.
//!
//! How much can cross is the RUN's own bound and needs none of its own: what crosses is what
//! the handler wrote, and what a handler may write at all is the response quota its delivery
//! carries ([`crate::state::execution`]). Each piece is handed to the address writing it as it
//! is written and nothing waits for the next, so the handover holds what one run has written
//! and not yet been written out — a copy of bytes the run is already holding.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::task::{Context, Poll};

use ::bytes::Bytes;
use ::tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};

/// The reserved name an address names its offer to deliver one answer LIVE under, on the leg
/// it hands to the plane.
///
/// A header of this emulator's own: it is read by the plane and never answered, and the value
/// is an id the address minted for ONE request, so a header of that name on a request from
/// outside names no offer that is still on the register.
pub const LIVE_ANSWER_HEADER: &str = "x-amz-emulator-function-url-live-answer";

/// How many bytes may be HELD while the head of an answer is still undecided.
///
/// What holds them is the announcement: a metadata document naming a status and the response's
/// headers, written ahead of the first byte of the body. A document that has not ended inside
/// this much is no announcement being written, so such an answer is delivered as the one that
/// announced nothing it is and every write of it goes out as it happens. The figure is a
/// ceiling of this emulator's own, chosen well above any such document: what it bounds is how
/// long a client waits for the first byte of an answer whose bytes could still be announcing
/// one, and how much deciding that can cost.
const MAX_ANNOUNCEMENT_BYTES: usize = 64 * 1024;

/// The HEAD of an answer as it travels over the handover: the status it goes out under, and
/// the headers it carries — one entry per value, so a header named more than once travels as
/// the values it was named with.
pub type Head = (u16, Vec<(String, String)>);

/// One piece of an answer being delivered while the run that writes it is still going.
#[derive(Debug, Clone)]
pub enum Delivered {
    /// The HEAD of the answer: the status and the headers it goes out with, which is what the
    /// handler's announcement and the request between them decided. It travels once, ahead of
    /// every byte of the body.
    Head {
        /// The status the answer is written under.
        status: u16,
        /// Its headers, in the order the answer carries them — one entry per value, so a
        /// header named more than once travels as the values it was named with.
        headers: Vec<(String, String)>,
    },
    /// Bytes the handler WROTE, as it wrote them.
    Wrote(Bytes),
}

/// What a run hands each write of a response-streaming handler to, as it happens.
///
/// It is a trait so that the INVOCATION carries only the handover and nothing of what is done
/// with it ([`crate::state::Invocation::live`]): the engine running the handler calls this and
/// knows nothing about the connection on the other end.
pub trait WrittenLive: Send + Sync + ::std::fmt::Debug {
    /// One write of the handler, with the text it wrote.
    fn wrote(&self, text: &str);
}

/// The offers to deliver an answer live that are in flight in this process, each under the id
/// the address that made it minted for one request.
///
/// A register rather than a value on this service's store: an offer is the two halves of ONE
/// request in flight finding each other, it outlives no request, and the address that made it
/// takes it off the register when the request is answered ([`Awaited`]'s drop). The ids are
/// minted per request ([`offered`]), so no two offers can collide however many engines this
/// process serves.
fn awaited() -> &'static Mutex<HashMap<String, UnboundedSender<Delivered>>> {
    static AWAITED: OnceLock<Mutex<HashMap<String, UnboundedSender<Delivered>>>> = OnceLock::new();
    AWAITED.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Offer to deliver one request's answer LIVE, and report the end it arrives on.
///
/// The caller names the offer on the leg it hands over, under [`LIVE_ANSWER_HEADER`].
#[must_use]
pub fn offered() -> Awaited {
    let id = crate::state::mint_request_id();
    let (delivered, arriving) = unbounded_channel();
    awaited()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(id.clone(), delivered);
    Awaited {
        id,
        arriving,
        early: Vec::new(),
    }
}

/// The offer the request named in `named` made, taken OFF the register — `None` for a request
/// that names none, one whose offer was already claimed, and one naming an id no address of
/// this process offered.
///
/// Taken rather than read: one answer is delivered to the one address that asked for it.
#[must_use]
pub fn claimed(named: Option<&str>) -> Option<UnboundedSender<Delivered>> {
    let id = named?;
    awaited()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(id)
}

/// The end of the handover an ADDRESS holds: where the head of the answer it offered to
/// deliver live arrives, and then the bytes.
#[derive(Debug)]
pub struct Awaited {
    /// The id the offer is named by on the leg handed over.
    id: String,
    /// Where the pieces of the answer arrive.
    arriving: UnboundedReceiver<Delivered>,
    /// Bytes that arrived before the head did, kept so that nothing the handler wrote is
    /// dropped: they are the first bytes of the body.
    early: Vec<Bytes>,
}

/// Takes the offer off the register, so an answer no plane claimed leaves nothing behind.
impl Drop for Awaited {
    fn drop(&mut self) {
        awaited()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.id);
    }
}

impl Awaited {
    /// The id this offer is named by, which the leg handed over carries.
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }

    /// The HEAD of the live answer, once the run has written enough for it to be read — and
    /// `None` for a run that never began one, whose whole answer is the plane's own.
    pub async fn head(&mut self) -> Option<Head> {
        while let Some(delivered) = self.arriving.recv().await {
            match delivered {
                Delivered::Head { status, headers } => return Some((status, headers)),
                // Bytes ahead of the head: kept for the body rather than dropped.
                Delivered::Wrote(bytes) => self.early.push(bytes),
            }
        }
        None
    }

    /// The next bytes of the body, for the connection writing it: `Pending` while the handler
    /// has written nothing more, and `None` once the answer is over.
    pub fn poll_wrote(&mut self, cx: &mut Context<'_>) -> Poll<Option<Bytes>> {
        if !self.early.is_empty() {
            return Poll::Ready(Some(self.early.remove(0)));
        }
        loop {
            match self.arriving.poll_recv(cx) {
                Poll::Ready(Some(Delivered::Wrote(bytes))) => return Poll::Ready(Some(bytes)),
                // A second head says nothing about the body; the head of this answer has
                // already gone out.
                Poll::Ready(Some(Delivered::Head { .. })) => {}
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

/// The answer of ONE response-streaming run, handed over as the handler writes it.
///
/// The HEAD is read off the handler's own announcement by the one reading of such an answer
/// this crate has ([`crate::service::function_url::event::mapped_stream`]), so what a client
/// of a live answer is told and what the plane's own whole response says cannot differ. The
/// headers every answer of the request carries whatever the handler wrote — the id of the
/// request, and the permission the endpoint's CORS settings grant — are handed in by the plane
/// ([`Self::new`]), because they are the REQUEST's and no part of what the handler announced.
#[derive(Debug)]
pub struct LiveAnswer {
    /// What this answer has written so far, and where it is handed over.
    held: Mutex<Held>,
    /// The headers the answer carries beside the ones the handler announced.
    also: Vec<(String, String)>,
}

/// What one live answer has got to: where it is handed over, what has been written, and
/// whether the head has gone out.
#[derive(Debug)]
struct Held {
    /// Where the pieces are handed over, and `None` once the answer is over.
    delivered: Option<UnboundedSender<Delivered>>,
    /// Whether the head has gone out, after which every write is body bytes.
    begun: bool,
    /// Bytes written but not handed over yet, because what the head says still depends on
    /// them: an answer whose bytes so far could still be the handler's ANNOUNCEMENT is held
    /// until those bytes decide.
    pending: Vec<u8>,
    /// From where [`Held::pending`] still has to be searched for the eight bytes that END an
    /// announcement: everything before it has been searched already, so one write's bytes are
    /// looked at once and a terminator split across two writes is still found.
    searched: usize,
    /// Whether an announcement can still be coming, once the first non-blank byte of the
    /// answer has settled it ([`can_still_announce`]), and `None` while nothing but blanks has
    /// been written. Settled ONCE: the first byte decides it for the whole answer.
    opens: Option<bool>,
    /// Whether this answer is delivered live at all: an announcement that describes NO
    /// response is no answer to write to a client, so such a run is left to the plane's own
    /// whole response, which answers it as the gateway failure it is.
    withdrawn: bool,
}

impl LiveAnswer {
    /// The handover of one run's answer: where it is delivered, and the headers the answer
    /// carries beside the ones the handler announces.
    #[must_use]
    pub fn new(delivered: UnboundedSender<Delivered>, also: Vec<(String, String)>) -> Self {
        Self {
            held: Mutex::new(Held {
                delivered: Some(delivered),
                begun: false,
                pending: Vec::new(),
                searched: 0,
                opens: None,
                withdrawn: false,
            }),
            also,
        }
    }

    /// The answer is OVER: the run has ended, so nothing more will be written and the
    /// connection writing the body can finish it.
    ///
    /// Called when the run the answer belongs to has answered, however it answered — so a run
    /// this emulator gave up on ends the body it had begun rather than leaving a client reading
    /// one that never ends.
    pub fn ended(&self) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.delivered = None;
    }

    /// Hand `piece` over, if this answer is still being delivered.
    fn hand_over(held: &mut Held, piece: Delivered) {
        let Some(delivered) = held.delivered.as_ref() else {
            return;
        };
        if delivered.send(piece).is_err() {
            // The address that offered to deliver this answer is gone — the client closed the
            // connection, or the request was answered otherwise. The run goes on and its whole
            // answer is still the plane's to report.
            held.delivered = None;
        }
    }
}

impl WrittenLive for LiveAnswer {
    fn wrote(&self, text: &str) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if held.withdrawn || held.delivered.is_none() {
            return;
        }
        if held.begun {
            Self::hand_over(&mut held, Delivered::Wrote(Bytes::copy_from_slice(text.as_bytes())));
            return;
        }
        // Whether an announcement can still be coming: the first non-blank byte of the answer
        // settles it, so it is read off the bytes that just arrived and never again.
        if held.opens.is_none() {
            held.opens = can_still_announce(text.as_bytes());
        }
        let searched = held.searched;
        held.pending.extend_from_slice(text.as_bytes());
        // The eight bytes that END an announcement, looked for in the bytes not searched yet:
        // each byte is looked at once over the whole answer, and a terminator written across
        // two writes is still found because the search begins where one could have started.
        let ended = held
            .pending
            .get(searched..)
            .is_some_and(|arrived| {
                arrived
                    .windows(::service_common::response_stream_prelude::PRELUDE_TERMINATOR.len())
                    .any(|window| {
                        window == ::service_common::response_stream_prelude::PRELUDE_TERMINATOR
                    })
            });
        held.searched = held.pending.len().saturating_sub(
            ::service_common::response_stream_prelude::PRELUDE_TERMINATOR.len() - 1,
        );
        // Held while an announcement could still be coming, and only up to the ceiling on
        // what one may hold ([`MAX_ANNOUNCEMENT_BYTES`]): past it, nothing being written here
        // is an announcement.
        if !ended
            && held.opens.unwrap_or(true)
            && held.pending.len() <= MAX_ANNOUNCEMENT_BYTES
        {
            return;
        }
        let written = ::std::mem::take(&mut held.pending);
        // The document itself is read ONCE, here, where the bytes that end it were found.
        let announced = if ended {
            ::service_common::response_stream_prelude::announced(&written)
        } else {
            None
        };
        let body_at = announced.map_or(0, |(_metadata, body_at)| body_at);
        // `get` rather than a slice index: the bytes are the HANDLER's, so where the
        // announcement ended is checked here rather than trusted.
        let announcement = written.get(..body_at).unwrap_or_default();
        match crate::service::function_url::event::mapped_stream(announcement) {
            crate::service::function_url::event::Mapped::Response {
                status, headers, ..
            } => {
                let mut carried = headers;
                carried.extend(self.also.iter().cloned());
                Self::hand_over(&mut held, Delivered::Head { status, headers: carried });
                held.begun = true;
                let body = Bytes::copy_from_slice(written.get(body_at..).unwrap_or_default());
                if !body.is_empty() {
                    Self::hand_over(&mut held, Delivered::Wrote(body));
                }
            }
            // The handler announced something that describes no response: there is no head to
            // write, so nothing of this answer is delivered live and the plane's own response
            // is what the client is told.
            crate::service::function_url::event::Mapped::Malformed(_) => held.withdrawn = true,
        }
    }
}

/// Whether the bytes `arrived` leave an ANNOUNCEMENT still possible: `Some(true)` for bytes
/// that could open one, `Some(false)` for bytes that cannot, and `None` while nothing but
/// blanks has arrived and either is still open.
///
/// An announcement is a JSON OBJECT followed by the eight bytes that end it
/// (`service_common::response_stream_prelude`), so the FIRST non-blank byte of an answer
/// settles this for the whole answer: an answer that opens with anything else announced
/// nothing, and its head goes out with its first write.
///
/// It is why the head of an answer is not always written the instant the first byte is: what
/// the head SAYS is read off that announcement, so an answer that may still be announcing its
/// response is held until the bytes decide.
fn can_still_announce(arrived: &[u8]) -> Option<bool> {
    arrived
        .iter()
        .find(|byte| !byte.is_ascii_whitespace())
        .map(|opens| *opens == b'{')
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The handover of one answer, and the end its pieces arrive on.
    fn handover() -> (LiveAnswer, UnboundedReceiver<Delivered>) {
        let (delivered, arriving) = unbounded_channel();
        (
            LiveAnswer::new(
                delivered,
                vec![("x-amzn-requestid".to_string(), "the-request".to_string())],
            ),
            arriving,
        )
    }

    /// Everything that has arrived on `arriving`, as the head and the body bytes.
    fn arrived(arriving: &mut UnboundedReceiver<Delivered>) -> (Option<Head>, Vec<u8>) {
        let mut head = None;
        let mut body = Vec::new();
        while let Ok(piece) = arriving.try_recv() {
            match piece {
                Delivered::Head { status, headers } => head = Some((status, headers)),
                Delivered::Wrote(bytes) => body.extend_from_slice(&bytes),
            }
        }
        (head, body)
    }

    /// RULE: each write of a handler that announced nothing is handed over AS IT IS WRITTEN,
    /// under the head such an answer carries.
    #[test]
    fn a_write_of_an_unannounced_answer_is_handed_over_at_once() {
        let (answer, mut arriving) = handover();
        answer.wrote("part-0;");
        let (head, body) = arrived(&mut arriving);
        let (status, headers) = head.expect("the head goes out with the first write");
        assert_eq!(
            status, 200,
            "case \"an answer that announced nothing\": expected the inferred status, got \
             {status}"
        );
        assert!(
            headers.contains(&(
                "content-type".to_string(),
                "application/octet-stream".to_string()
            )),
            "case \"an answer that announced nothing\": expected the streamed media type, got \
             {headers:?}"
        );
        assert!(
            headers.contains(&("x-amzn-requestid".to_string(), "the-request".to_string())),
            "case \"an answer that announced nothing\": expected the request's own headers, got \
             {headers:?}"
        );
        assert_eq!(
            body,
            b"part-0;".to_vec(),
            "case \"an answer that announced nothing\": expected the first write, got {:?}",
            String::from_utf8_lossy(&body)
        );
        answer.wrote("part-1;");
        let (head, body) = arrived(&mut arriving);
        assert!(
            head.is_none(),
            "case \"a later write\": the head travels once, got {head:?}"
        );
        assert_eq!(
            body,
            b"part-1;".to_vec(),
            "case \"a later write\": expected that write alone, got {:?}",
            String::from_utf8_lossy(&body)
        );
    }

    /// RULE: the head of an ANNOUNCED answer is what the announcement describes, and the bytes
    /// after the announcement are the body.
    #[test]
    fn an_announced_answer_goes_out_under_what_it_announced() {
        let (answer, mut arriving) = handover();
        answer.wrote("{\"statusCode\":201,\"headers\":{\"x-written-by\":\"the handler\"}}");
        let (held, nothing) = arrived(&mut arriving);
        assert!(
            held.is_none() && nothing.is_empty(),
            "case \"an announcement still being written\": nothing goes out until the bytes \
             decide, got {held:?} and {nothing:?}"
        );
        answer.wrote("\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}\u{0}");
        answer.wrote("shaped body");
        let (head, body) = arrived(&mut arriving);
        let (status, headers) = head.expect("the announcement is the head");
        assert_eq!(
            status, 201,
            "case \"an announced answer\": expected the announced status, got {status}"
        );
        assert!(
            headers.contains(&("x-written-by".to_string(), "the handler".to_string())),
            "case \"an announced answer\": expected the announced header, got {headers:?}"
        );
        assert_eq!(
            body,
            b"shaped body".to_vec(),
            "case \"an announced answer\": expected the bytes after the announcement, got {:?}",
            String::from_utf8_lossy(&body)
        );
    }

    /// RULE: bytes that can no longer open an announcement are an answer that announced
    /// nothing, settled by the FIRST non-blank byte written; blanks alone settle nothing.
    #[test]
    fn the_first_byte_written_settles_whether_an_announcement_can_still_come() {
        for (case, written, announcing) in [
            ("an object", "{\"a\":1}", Some(true)),
            ("an object being written", "{\"a\":", Some(true)),
            ("an object after blanks", "  {", Some(true)),
            ("blanks alone", "  ", None),
            ("text", "part-0;", Some(false)),
            ("an array", "[1,2]", Some(false)),
            ("a number", "17", Some(false)),
        ] {
            let settled = can_still_announce(written.as_bytes());
            assert_eq!(
                settled, announcing,
                "case {case:?}: expected can_still_announce to be {announcing:?}, got {settled:?}"
            );
        }
    }

    /// RULE: an answer whose bytes could still be announcing one is held only up to the
    /// ceiling on what may be held ([`MAX_ANNOUNCEMENT_BYTES`]): past it the answer is the one
    /// that announced nothing it is, and its bytes go out.
    #[test]
    fn an_announcement_that_never_ends_is_held_only_to_the_ceiling() {
        let (answer, mut arriving) = handover();
        let write = "{".to_string() + &"a".repeat(1023);
        let mut written = 0_usize;
        while written <= MAX_ANNOUNCEMENT_BYTES {
            answer.wrote(&write);
            written += write.len();
        }
        let (head, body) = arrived(&mut arriving);
        let (status, _headers) = head.expect("the head goes out once the ceiling is passed");
        assert_eq!(
            status, 200,
            "case \"an announcement that never ends\": expected the inferred status, got {status}"
        );
        assert_eq!(
            body.len(),
            written,
            "case \"an announcement that never ends\": expected every byte written, got {} of {}",
            body.len(),
            written
        );
    }

    /// RULE: an offer is claimed by the plane serving the leg that names it, once — and an
    /// offer nobody claimed leaves nothing on the register.
    #[test]
    fn an_offer_is_claimed_once_and_by_the_request_that_names_it() {
        let offer = offered();
        let id = offer.id().to_string();
        assert!(
            claimed(Some("an-id-nothing-offered")).is_none(),
            "case \"an id nothing offered\": expected no offer, got one"
        );
        assert!(
            claimed(None).is_none(),
            "case \"a request naming no offer\": expected no offer, got one"
        );
        assert!(
            claimed(Some(&id)).is_some(),
            "case \"the offer's own id\": expected the offer to be claimed"
        );
        assert!(
            claimed(Some(&id)).is_none(),
            "case \"the same id twice\": expected the offer to be claimed once"
        );
        drop(offer);
        assert!(
            awaited()
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&id)
                .is_none(),
            "case \"an offer that was dropped\": expected it off the register"
        );
    }
}
