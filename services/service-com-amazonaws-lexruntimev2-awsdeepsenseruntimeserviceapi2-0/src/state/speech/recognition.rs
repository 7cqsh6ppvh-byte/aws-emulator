// SPDX-License-Identifier: CC0-1.0

//! What the AUDIO of a request is HEARD as.
//!
//! `RecognizeUtterance`'s `inputStream` carries "user input in PCM or Opus audio
//! format or text format as described in the requestContentType parameter", and
//! the turn taken from a spoken request is the same turn a typed one takes — once
//! the words are known. Deciding what they are is this module's work, and it is
//! done the way a closed-vocabulary recogniser does it:
//!
//! 1. the declared encoding is read off `requestContentType`, whose parameters
//!    say how the bytes are laid out ([`request_audio`]), and the samples are
//!    mixed to one channel and measured at [`ANALYSIS_RATE`];
//! 2. the signal is turned into a sequence of spectral readings — the energy in
//!    each of [`BANDS`] over a short window, moved along the signal — with the
//!    silence at either end dropped and the loudness normalised away, so what is
//!    compared is the SHAPE of what was said and not how loudly or how far from
//!    the microphone it was said;
//! 3. every reading the addressed bot could hear — the sample utterances of its
//!    intents, with each slot placeholder filled by a value that slot's type
//!    declares, and each of those values on its own — is spoken through the same
//!    acoustic model and measured the same way ([`hearable`]), which is the
//!    vocabulary a built locale defines and nothing wider: "interpret the user
//!    input using the machine learning model built for the bot";
//! 4. the input is aligned against each of them (dynamic time warping, which is
//!    what makes a slow and a fast delivery of one utterance the same reading)
//!    and the closest one is what was heard, with the closeness of the alignment
//!    as its `transcriptionConfidence`.
//!
//! So the transcript is COMPUTED from the samples: a different signal aligns
//! differently and is heard as something else, audio carrying no speech at all is
//! heard as nothing ([`Heard`] is then `None`), and a bot that declares no
//! utterance has nothing its locale can hear.
//!
//! The acoustic model is the emulator's own Amazon Polly synthesiser — the
//! source-filter model in
//! `service_com_amazonaws_polly_parrot_v1::ops::synthesize_speech`, reused here
//! rather than copied, so one description of how a phoneme sounds serves both
//! ends of a spoken turn.

use service_com_amazonaws_polly_parrot_v1::ops::synthesize_speech as synthesis;

use crate::state::bot_model::BotLocaleModel;

/// The rate every reading is measured at, in Hz.
///
/// The lowest rate the modelled request formats carry (`audio/lpcm;
/// sample-rate=8000`), so a stream that arrives at a higher one is measured at
/// this one and a stream that arrives at this one is measured as it came: the
/// readings of an input and of a candidate are then comparable whatever the
/// caller sent, and the band this rate carries (up to 4 kHz) holds the formants
/// that tell one speech sound from another.
pub const ANALYSIS_RATE: u32 = 8000;

/// The window one spectral reading is taken over, in samples at
/// [`ANALYSIS_RATE`] — 32 ms, long enough to hold several pitch periods of any
/// voice and short enough that one speech sound does not change inside it.
const FRAME_SAMPLES: usize = 256;

/// How far the window moves between readings, in samples at [`ANALYSIS_RATE`]
/// (16 ms), so successive readings overlap and a short sound is not stepped
/// over.
const HOP_SAMPLES: usize = 128;

/// The frequency bands each reading measures, in Hz: a filterbank over the band
/// [`ANALYSIS_RATE`] carries, narrow where the first formants of speech sit and
/// wider above them, as hearing itself is.
pub const BANDS: [(f32, f32); 12] = [
    (100.0, 200.0),
    (200.0, 300.0),
    (300.0, 400.0),
    (400.0, 550.0),
    (550.0, 700.0),
    (700.0, 900.0),
    (900.0, 1150.0),
    (1150.0, 1450.0),
    (1450.0, 1800.0),
    (1800.0, 2250.0),
    (2250.0, 2800.0),
    (2800.0, 3400.0),
];

/// How many frequencies inside one band its energy is measured at.
const PROBES_PER_BAND: usize = 2;

/// One spectral reading: the energy of each band of [`BANDS`].
type Reading = [f32; BANDS.len()];

/// The most seconds of audio one turn is heard from.
///
/// A turn is one utterance, and `RecognizeText` bounds the same utterance at
/// 1024 characters ([`crate::state::MAX_UTTERANCE_CHARS`]) — far less speech
/// than this. The payload is caller-supplied and the model cannot bound it, so
/// the reading stops here however long the stream is.
const MAX_AUDIO_SECONDS: usize = 15;

/// The most readings one locale's vocabulary offers, so the work of hearing one
/// turn is bounded by this emulator and not by how many values a bot declares.
const MAX_HEARABLE: usize = 48;

/// The most spectral readings of ONE signal that are aligned.
///
/// The alignment of two sequences costs the product of their lengths, and both
/// sides of it are caller-driven — the audio is the caller's payload and the
/// candidates are the bot's vocabulary — so the length of the longer side is
/// capped here: a turn is one utterance, and this is some six seconds of speech
/// at [`HOP_SAMPLES`], well past the longest sample utterance a bot declares. A
/// signal carrying more is aligned on its first readings rather than making one
/// request cost unbounded work.
const MAX_READING_FRAMES: usize = 384;

/// The most values one slot placeholder of a sample utterance is filled with.
const MAX_SLOT_FILLS: usize = 8;

/// The most `{SlotName}` placeholders of ONE sample utterance that are filled.
///
/// The expansion of an utterance is the product of the values of the slots it
/// names, so the number of slots read out of it is capped as well as the values
/// per slot: an utterance naming more is read as far as this and no further.
const MAX_PLACEHOLDERS: usize = 4;

/// How quiet a window has to be, as a fraction of the loudest window, to be the
/// silence around an utterance rather than part of it.
const SILENCE_FRACTION: f32 = 0.05;

/// How many windows of speech a signal has to carry to be heard at all: below
/// this there is no utterance to align, only a click or a moment of noise.
const MIN_SPEECH_FRAMES: usize = 4;

/// How far below the loudest window of a signal a band's energy is treated as
/// carrying nothing, as a fraction of it (some 50 dB down).
///
/// The readings are compared on a logarithmic scale, which without a floor
/// magnifies the quietest parts of a signal — a channel's hiss, a coarse
/// quantiser's step — into a spectral shape of their own. The floor is relative
/// to the signal itself, so it says "far below what was said here" rather than
/// naming an absolute level a recording may sit anywhere around.
const SPECTRAL_FLOOR: f32 = 1e-5;

/// What was heard in the audio of a request.
#[derive(Debug, Clone)]
pub struct Heard {
    /// The words the audio was heard as — "the text used to process the request"
    /// (`RecognizeUtteranceResponse$inputTranscript`).
    pub transcript: String,
    /// How close the alignment that produced it was, as the modelled confidence
    /// "between 0.00 and 1.00" (`ConfidenceScore$score`).
    pub confidence: f64,
}

/// The layout of a LINEAR PCM request payload, as its content type declares it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinearPcm {
    /// Samples per second.
    pub sample_rate: u32,
    /// Bits per sample.
    pub sample_size_bits: u16,
    /// Interleaved channels.
    pub channel_count: u16,
    /// Whether each sample's bytes are most-significant first.
    pub big_endian: bool,
}

/// The audio encoding a request declares, of the ones
/// `RecognizeUtteranceRequest$requestContentType` lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestAudio {
    /// One of the three PCM spellings of [`PCM_SPELLINGS`], whose parameters
    /// give the layout.
    LinearPcm(LinearPcm),
    /// The Opus one, [`OPUS_PREFIX`].
    Opus,
}

/// The LINEAR PCM spellings `requestContentType` lists, each with the sample
/// rate the prefix means on its own — "audio/l16; rate=16000; channels=1",
/// "audio/x-l16; sample-rate=16000; channel-count=1" and "audio/lpcm;
/// sample-rate=8000; sample-size-bits=16; channel-count=1; is-big-endian=false".
///
/// This and [`OPUS_PREFIX`] are the whole of the audio side of that member's
/// closed list, enumerated once: a request declaring anything else declares no
/// audio format this service reads.
pub const PCM_SPELLINGS: [(&str, u32); 3] = [
    ("audio/lpcm", 8000),
    ("audio/x-l16", 16000),
    ("audio/l16", 16000),
];

/// The OPUS encoding the same member lists:
/// `audio/x-cbr-opus-with-preamble;preamble-size=0;bit-rate=256000;frame-size-milliseconds=4`.
pub const OPUS_PREFIX: &str = "audio/x-cbr-opus-with-preamble";

/// Every audio prefix a REQUEST may declare: the PCM spellings and the Opus one,
/// read off the one enumeration above so no second copy of the member's list can
/// drift from it.
pub fn audio_request_prefixes() -> Vec<&'static str> {
    PCM_SPELLINGS
        .iter()
        .map(|(prefix, _)| *prefix)
        .chain([OPUS_PREFIX])
        .collect()
}

/// The encoding `content_type` declares, or `None` for a value that is none of
/// the audio prefixes the member lists.
///
/// "The header must start with one of the following prefixes", so the prefix
/// names the encoding and its parameters fill in the layout; a parameter the
/// value omits takes the default the member's own example carries, which is what
/// the prefix means on its own.
pub fn request_audio(content_type: &str) -> Option<RequestAudio> {
    let normalized = content_type.trim().to_ascii_lowercase();
    let mut parts = normalized.split(';');
    let media_type = parts.next().unwrap_or_default().trim().to_string();
    let parameters: Vec<(String, String)> = parts
        .filter_map(|parameter| {
            let (name, value) = parameter.split_once('=')?;
            Some((name.trim().to_string(), value.trim().to_string()))
        })
        .collect();
    let parameter = |names: &[&str]| -> Option<String> {
        parameters
            .iter()
            .find(|(name, _)| names.contains(&name.as_str()))
            .map(|(_, value)| value.clone())
    };
    let number = |names: &[&str], default: u32| -> u32 {
        parameter(names)
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(default)
    };

    if media_type.starts_with(OPUS_PREFIX) {
        return Some(RequestAudio::Opus);
    }
    // The PCM spellings, matched by prefix in the order they are enumerated so
    // the longer spelling wins over the shorter one it starts with. "PCM format,
    // audio data must be in little-endian byte order", so a value that does not
    // say otherwise is little-endian.
    let (_, default_rate) = PCM_SPELLINGS
        .iter()
        .find(|(prefix, _)| media_type.starts_with(prefix))?;
    // Every PCM spelling the member lists is 16-bit, which is what `audio/l16`
    // and `audio/x-l16` say in their own names and what the `audio/lpcm` example
    // carries as `sample-size-bits`.
    const DEFAULT_SAMPLE_SIZE_BITS: u32 = 16;
    Some(RequestAudio::LinearPcm(LinearPcm {
        sample_rate: number(&["rate", "sample-rate"], *default_rate).clamp(1, 192_000),
        sample_size_bits: u16::try_from(number(
            &["sample-size-bits"],
            DEFAULT_SAMPLE_SIZE_BITS,
        ))
        .unwrap_or(0),
        channel_count: u16::try_from(number(&["channels", "channel-count"], 1)).unwrap_or(1),
        big_endian: parameter(&["is-big-endian"]).as_deref() == Some("true"),
    }))
}

/// The audio a request declared is in a form this process reads no samples out
/// of, so nothing can be heard in it — a codec rather than a layout.
///
/// Carried as its own answer so it is never confused with a signal that was READ
/// and carried no speech: the one is a request this emulator cannot serve, the
/// other is a turn with nothing said in it.
#[derive(Debug, Clone)]
pub struct AudioUnreadable {
    /// What the request declared, the sentence's only variable part.
    declared: String,
}

impl AudioUnreadable {
    /// What to tell the caller: which encoding arrived and which ones are read.
    /// The wording is this emulator's own — what Amazon Lex V2 answers when its
    /// own speech recognition cannot read a stream is not a sentence this service
    /// has a recorded or documented form of.
    pub fn message(&self) -> String {
        format!(
            "requestContentType {} declares audio this emulator reads no samples out of; \
             send the utterance in one of the linear PCM encodings ({})",
            self.declared,
            PCM_SPELLINGS
                .iter()
                .map(|(prefix, _)| *prefix)
                .collect::<Vec<&str>>()
                .join(", ")
        )
    }
}

/// What the audio of this request is heard as, against the vocabulary of the
/// addressed locale: `Ok(Some(..))` for a signal a reading was aligned to,
/// `Ok(None)` for one that was read and carries no speech at all, and
/// [`AudioUnreadable`] for an encoding no samples can be read out of.
pub fn heard(
    payload: &[u8],
    audio: RequestAudio,
    model: &BotLocaleModel,
) -> Result<Option<Heard>, AudioUnreadable> {
    let samples = samples(payload, audio)?;
    let Some(spoken) = reading_of(&samples) else {
        return Ok(None);
    };
    let mut best: Option<(String, f32)> = None;
    for candidate in hearable(model) {
        // A reading the synthesiser cannot speak, or that is too short to align,
        // offers nothing to compare the audio with.
        let Some(spoken_reading) = spoken_candidate(&candidate) else {
            continue;
        };
        let Some(reading) = reading_of(&spoken_reading) else {
            continue;
        };
        let distance = alignment_distance(&spoken, &reading);
        if best.as_ref().is_none_or(|(_, closest)| distance < *closest) {
            best = Some((candidate, distance));
        }
    }
    let Some((transcript, distance)) = best else {
        return Ok(None);
    };
    Ok(Some(Heard {
        transcript,
        confidence: confidence(distance),
    }))
}

/// The mono samples of `payload`, measured at [`ANALYSIS_RATE`].
///
/// [`AudioUnreadable`] for a payload whose declared encoding this process reads
/// no samples out of: the Opus one, whose frames are a codec's and not a
/// layout's, and a PCM sample size the three PCM spellings do not carry. Such a
/// request is answered as one this emulator cannot serve, never as a signal that
/// carried no speech.
fn samples(payload: &[u8], audio: RequestAudio) -> Result<Vec<f32>, AudioUnreadable> {
    let RequestAudio::LinearPcm(layout) = audio else {
        return Err(AudioUnreadable {
            declared: OPUS_PREFIX.to_string(),
        });
    };
    let channels = usize::from(layout.channel_count.max(1));
    let frame = match layout.sample_size_bits {
        8 => 1usize,
        16 => 2,
        bits => {
            return Err(AudioUnreadable {
                declared: format!("a sample size of {bits} bits"),
            })
        }
    };
    let stride = frame * channels;
    // The reading stops at the bound whatever the stream carries past it.
    let limit = MAX_AUDIO_SECONDS
        .saturating_mul(usize::try_from(layout.sample_rate).unwrap_or(1))
        .saturating_mul(stride);
    let read = &payload[..payload.len().min(limit)];
    let mut samples: Vec<f32> = Vec::with_capacity(read.len() / stride.max(1));
    for group in read.chunks_exact(stride) {
        let mixed: f32 = group
            .chunks_exact(frame)
            .map(|sample| match (frame, layout.big_endian) {
                (1, _) => f32::from(sample[0] as i8) / f32::from(i8::MAX),
                (_, true) => {
                    f32::from(i16::from_be_bytes([sample[0], sample[1]])) / f32::from(i16::MAX)
                }
                _ => f32::from(i16::from_le_bytes([sample[0], sample[1]])) / f32::from(i16::MAX),
            })
            .sum::<f32>()
            / channels as f32;
        samples.push(mixed);
    }
    Ok(measured_at_analysis_rate(samples, layout.sample_rate))
}

/// `samples`, taken at `rate`, as samples at [`ANALYSIS_RATE`]: the value at
/// each new instant read off the two original samples around it, which is what
/// keeps the shape of the signal when the rate changes.
fn measured_at_analysis_rate(samples: Vec<f32>, rate: u32) -> Vec<f32> {
    if rate == ANALYSIS_RATE || samples.len() < 2 {
        return samples;
    }
    let ratio = f64::from(ANALYSIS_RATE) / f64::from(rate.max(1));
    // The count is bounded explicitly, not only by the bound the reader above
    // applies to the bytes it reads: the rate a request DECLARES is caller input,
    // and a very low one would otherwise multiply a short payload into a long
    // signal.
    let limit = MAX_AUDIO_SECONDS.saturating_mul(ANALYSIS_RATE as usize);
    let count = (((samples.len() as f64) * ratio) as usize).min(limit);
    (0..count)
        .map(|index| {
            let at = index as f64 / ratio;
            let left = at.floor() as usize;
            let fraction = (at - at.floor()) as f32;
            let first = samples[left.min(samples.len() - 1)];
            let second = samples[(left + 1).min(samples.len() - 1)];
            first + (second - first) * fraction
        })
        .collect()
}

/// The sequence of spectral readings `samples` carries, with the silence at
/// either end dropped and the loudness normalised away — or `None` when it
/// carries no speech at all.
fn reading_of(samples: &[f32]) -> Option<Vec<Reading>> {
    if samples.len() < FRAME_SAMPLES {
        return None;
    }
    let window: Vec<f32> = (0..FRAME_SAMPLES)
        .map(|index| {
            // A raised-cosine taper, so the ends of the window do not smear
            // energy across the spectrum.
            0.5 * (1.0
                - (2.0 * std::f32::consts::PI * index as f32 / FRAME_SAMPLES as f32).cos())
        })
        .collect();
    let mut powers: Vec<Reading> = Vec::new();
    let mut loudness: Vec<f32> = Vec::new();
    let mut tapered = vec![0.0f32; FRAME_SAMPLES];
    let mut at = 0usize;
    while at + FRAME_SAMPLES <= samples.len() {
        for (index, slot) in tapered.iter_mut().enumerate() {
            *slot = samples[at + index] * window[index];
        }
        let mut reading = [0.0f32; BANDS.len()];
        for (band, (low, high)) in BANDS.iter().enumerate() {
            let mut power = 0.0f32;
            for probe in 0..PROBES_PER_BAND {
                let fraction = (probe as f32 + 0.5) / PROBES_PER_BAND as f32;
                power += band_power(&tapered, low + (high - low) * fraction);
            }
            reading[band] = power / PROBES_PER_BAND as f32;
        }
        loudness.push(reading.iter().sum::<f32>());
        powers.push(reading);
        at += HOP_SAMPLES;
    }

    // The silence around an utterance is not part of it: a window far quieter
    // than the loudest one carries no speech, and only the stretch between the
    // first and the last window that does is aligned.
    let loudest = loudness.iter().fold(0.0f32, |top, one| top.max(*one));
    if loudest <= f32::EPSILON {
        return None;
    }
    let floor = loudest * SILENCE_FRACTION;
    let first = loudness.iter().position(|one| *one > floor)?;
    let last = loudness.iter().rposition(|one| *one > floor)?;
    let speech = &powers[first..=last];
    if speech.len() < MIN_SPEECH_FRAMES {
        return None;
    }
    // The alignment below costs the product of the two sequences' lengths, so the
    // readings one signal contributes to it are bounded ([`MAX_READING_FRAMES`]).
    let speech = &speech[..speech.len().min(MAX_READING_FRAMES)];

    // Each reading is the logarithm of the energies — the scale a spectrum is
    // compared on — with its own mean removed, which is what makes a loud and a
    // quiet delivery of one utterance the same reading, and with each band's
    // mean over the utterance removed too, which is what makes a microphone that
    // colours the signal one that does not.
    //
    // The logarithm is taken over a FLOOR proportional to the loudest window of
    // this signal ([`SPECTRAL_FLOOR`]): a band far below the utterance's own
    // level carries no speech, and without the floor the logarithm would magnify
    // whatever noise sits there — the hiss of a channel or the step of a coarse
    // quantiser — into a shape of its own.
    let floor_power = loudest * SPECTRAL_FLOOR;
    let mut readings: Vec<Reading> = speech
        .iter()
        .map(|reading| {
            let mut logged = [0.0f32; BANDS.len()];
            for (band, energy) in reading.iter().enumerate() {
                logged[band] = (energy + floor_power).ln();
            }
            let mean = logged.iter().sum::<f32>() / BANDS.len() as f32;
            for value in logged.iter_mut() {
                *value -= mean;
            }
            logged
        })
        .collect();
    for band in 0..BANDS.len() {
        let mean = readings.iter().map(|reading| reading[band]).sum::<f32>() / readings.len() as f32;
        for reading in readings.iter_mut() {
            reading[band] -= mean;
        }
    }
    Some(readings)
}

/// The energy of a tapered window at `frequency`, in Hz — one resonance of the
/// signal, computed over the window itself rather than over a transform of the
/// whole of it.
fn band_power(tapered: &[f32], frequency: f32) -> f32 {
    let angle = 2.0 * std::f32::consts::PI * frequency / ANALYSIS_RATE as f32;
    let coefficient = 2.0 * angle.cos();
    let mut last = 0.0f32;
    let mut before = 0.0f32;
    for sample in tapered {
        let next = sample + coefficient * last - before;
        before = last;
        last = next;
    }
    (last * last + before * before - coefficient * last * before).max(0.0)
}

/// How far apart two sequences of readings are, as the best alignment between
/// them costs per step.
///
/// Dynamic time warping: each reading of one sequence is matched to one or more
/// readings of the other, in order, and the alignment that costs least is the
/// distance — so one utterance spoken slowly and the same utterance spoken
/// quickly are close, which a reading-by-reading comparison would call far
/// apart.
fn alignment_distance(left: &[Reading], right: &[Reading]) -> f32 {
    let step = |one: &Reading, other: &Reading| -> f32 {
        one.iter()
            .zip(other.iter())
            .map(|(a, b)| (a - b) * (a - b))
            .sum::<f32>()
            .sqrt()
    };
    let mut previous: Vec<f32> = vec![f32::INFINITY; right.len() + 1];
    previous[0] = 0.0;
    for one in left {
        let mut current: Vec<f32> = vec![f32::INFINITY; right.len() + 1];
        for (column, other) in right.iter().enumerate() {
            let best = previous[column]
                .min(previous[column + 1])
                .min(current[column]);
            current[column + 1] = best + step(one, other);
        }
        previous = current;
    }
    let total = previous[right.len()];
    if !total.is_finite() {
        return f32::MAX;
    }
    total / (left.len() + right.len()) as f32
}

/// The confidence an alignment of this cost carries, as the modelled
/// `transcriptionConfidence` "between 0.00 and 1.00": a reading that aligns at
/// no cost is certain, and one that aligns badly is reported as the poor reading
/// it is rather than as a certainty.
fn confidence(distance: f32) -> f64 {
    let score = 1.0 / (1.0 + f64::from(distance.max(0.0)));
    // Two decimals, the precision Amazon Lex V2 reports a confidence to.
    (score * 100.0).round() / 100.0
}

/// `text` spoken through the acoustic model, as samples at [`ANALYSIS_RATE`], or
/// `None` for text the synthesiser cannot plan.
fn spoken_candidate(text: &str) -> Option<Vec<f32>> {
    let utterance = synthesis::plan::plan(text, "text", &synthesis::lexicon::Lexicons::default())
        .ok()?;
    Some(synthesis::render::render(
        &utterance,
        ANALYSIS_RATE,
        // The reading is of WHAT was said and not of who said it: the readings
        // have each window's loudness and each band's colour normalised away,
        // so the candidates are spoken in one voice, in the middle of the range
        // a voice can sit at.
        synthesis::render::Timbre::for_gender(None),
    ))
}

/// Everything the addressed locale can hear, as the text of each reading.
///
/// "Interpret the user input using the machine learning model built for the bot":
/// what a built locale can hear is what it was built with — the sample utterances
/// of its intents, with each `{SlotName}` placeholder filled by a value that
/// slot's type declares, and each of those values on its own, which is what an
/// answer to a slot prompt is. Bounded by [`MAX_HEARABLE`], so a locale with a
/// large vocabulary costs one turn no more than a small one.
pub fn hearable(model: &BotLocaleModel) -> Vec<String> {
    let mut readings: Vec<String> = Vec::new();
    for intent in &model.intents {
        for sample in &intent.sample_utterances {
            for filled in fillings(sample, intent) {
                offer(filled, &mut readings);
            }
        }
    }
    for intent in &model.intents {
        for slot in &intent.slots {
            for value in slot
                .slot_type
                .iter()
                .flat_map(|slot_type| slot_type.values.iter())
            {
                offer(value.value.clone(), &mut readings);
                for synonym in &value.synonyms {
                    offer(synonym.clone(), &mut readings);
                }
            }
        }
    }
    readings
}

/// Add one reading to the vocabulary, unless it is empty, already offered (the
/// same words through another intent or another value) or past
/// [`MAX_HEARABLE`].
fn offer(text: String, readings: &mut Vec<String>) {
    let text = text.trim().to_string();
    if text.is_empty() || readings.len() >= MAX_HEARABLE {
        return;
    }
    if !readings.iter().any(|held| held.eq_ignore_ascii_case(&text)) {
        readings.push(text);
    }
}

/// The readings one sample utterance stands for: itself, where it names no slot,
/// and otherwise one reading per value the slots it names declare — the words a
/// user saying that utterance would actually say.
///
/// The placeholders are read ONCE, off the utterance the bot author wrote, and
/// each is filled exactly once; text a substitution introduced is never scanned
/// again. So a declared value that itself looks like a placeholder is a word like
/// any other — it fills the slot and nothing re-expands it — and the work this
/// costs is bounded by the utterance's own placeholder count
/// ([`MAX_PLACEHOLDERS`]) however the bot was configured.
///
/// An utterance naming a slot whose type declares no vocabulary of its own — a
/// slot type Amazon Lex supplies, whose values are Amazon's and not the bot's —
/// stands for no reading at all: there is nothing in the bot to fill it with.
fn fillings(sample: &str, intent: &crate::state::bot_model::ModelIntent) -> Vec<String> {
    let mut filled = vec![sample.to_string()];
    for placeholder in placeholders_in(sample) {
        let values: Vec<String> = intent
            .slot(&placeholder)
            .and_then(|slot| slot.slot_type.as_ref())
            .map(|slot_type| {
                slot_type
                    .values
                    .iter()
                    .take(MAX_SLOT_FILLS)
                    .map(|value| value.value.clone())
                    .collect()
            })
            .unwrap_or_default();
        if values.is_empty() {
            return Vec::new();
        }
        let marker = format!("{{{placeholder}}}");
        filled = filled
            .iter()
            .flat_map(|text| {
                values
                    .iter()
                    .map(|value| text.replacen(&marker, value, 1))
                    .collect::<Vec<String>>()
            })
            .take(MAX_HEARABLE)
            .collect();
    }
    filled
}

/// The `{SlotName}` placeholders of ONE sample utterance, in the order the bot
/// author wrote them, at most [`MAX_PLACEHOLDERS`] of them and each name once.
///
/// Read off the utterance itself and never off a rewritten copy of it, which is
/// what makes the expansion above finite whatever a slot type declares.
fn placeholders_in(sample: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut rest = sample;
    while let Some(opening) = rest.find('{') {
        let after = &rest[opening + 1..];
        let Some(closing) = after.find('}') else {
            break;
        };
        let name = after[..closing].trim();
        if !name.is_empty() && !names.iter().any(|held| held.eq_ignore_ascii_case(name)) {
            names.push(name.to_string());
            if names.len() >= MAX_PLACEHOLDERS {
                break;
            }
        }
        rest = &after[closing + 1..];
    }
    names
}

#[cfg(test)]
mod tests {
    //! The recogniser, driven end to end over samples: what a content type
    //! declares, what a locale can hear, and that a signal is heard as what it
    //! carries rather than as whatever happens to be first.

    use super::*;
    use crate::state::bot_model::{
        BotLocaleModel, ModelIntent, ModelSlot, ModelSlotType, ModelSlotTypeValue,
    };

    /// The bot the readings below are heard against: one intent whose sample
    /// utterance names a slot, and a slot type declaring three values.
    fn locale() -> BotLocaleModel {
        BotLocaleModel {
            nlu_intent_confidence_threshold: 0.4,
            voice: None,
            intents: vec![ModelIntent {
                name: "OrderShake".to_string(),
                parent_intent_signature: None,
                sample_utterances: vec![
                    "i would like a {Flavor} shake".to_string(),
                    "order a shake".to_string(),
                ],
                slots: vec![ModelSlot {
                    name: "Flavor".to_string(),
                    required: true,
                    prompt_messages: Vec::new(),
                    max_retries: 2,
                    failure_messages: Vec::new(),
                    // One value is elicited for the slot, and the slot's
                    // vocabulary is the bot's own — so it is based on no built-in
                    // type of Amazon's — and nothing here logs a turn.
                    allow_multiple_values: false,
                    slot_type: Some(ModelSlotType {
                        resolution_strategy: "TopResolution".to_string(),
                        values: ["chocolate", "vanilla", "strawberry"]
                            .iter()
                            .map(|value| ModelSlotTypeValue {
                                value: (*value).to_string(),
                                synonyms: Vec::new(),
                            })
                            .collect(),
                    }),
                    built_in_slot_type: None,
                    obfuscated: false,
                    sub_slots: Vec::new(),
                    // The bot configures no code hook at any step of this
                    // dialog: what is under test is what the locale can HEAR.
                    elicitation_code_hook: None,
                    capture_code_hook: None,
                }],
                confirmation: None,
                closing_messages: Vec::new(),
                fulfillment: None,
                dialog_by_code_hook: false,
                initial_response_code_hook: None,
                input_contexts: Vec::new(),
                output_contexts: Vec::new(),
            }],
        }
    }

    /// `text` as a `audio/lpcm; sample-rate=8000; sample-size-bits=16;
    /// channel-count=1; is-big-endian=false` payload — 16-bit little-endian
    /// samples, the layout the member's own example declares.
    fn lpcm(text: &str, rate: u32) -> Vec<u8> {
        // The signal is produced at ANALYSIS_RATE; a payload declaring a whole
        // multiple of it carries the same signal at that rate, which the reader
        // brings back to this one ([`measured_at_analysis_rate`]).
        let repeats = usize::try_from(rate / ANALYSIS_RATE).unwrap_or(1).max(1);
        spoken_candidate(text)
            .expect("the text plans")
            .iter()
            .flat_map(|sample| {
                let quantized = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
                std::iter::repeat_n(quantized.to_le_bytes(), repeats).flatten()
            })
            .collect()
    }

    /// RULE: the prefix of `requestContentType` names the encoding and its
    /// parameters give the layout, with the member's own example defaulted where
    /// a parameter is absent.
    #[test]
    fn the_content_type_declares_the_layout() {
        // (case, requestContentType, the encoding owed)
        let rows: [(&str, &str, Option<RequestAudio>); 8] = [
            (
                "the lpcm example the member lists",
                "audio/lpcm; sample-rate=8000; sample-size-bits=16; channel-count=1; \
                 is-big-endian=false",
                Some(RequestAudio::LinearPcm(LinearPcm {
                    sample_rate: 8000,
                    sample_size_bits: 16,
                    channel_count: 1,
                    big_endian: false,
                })),
            ),
            (
                "lpcm with no parameters at all",
                "audio/lpcm",
                Some(RequestAudio::LinearPcm(LinearPcm {
                    sample_rate: 8000,
                    sample_size_bits: 16,
                    channel_count: 1,
                    big_endian: false,
                })),
            ),
            (
                "the l16 spelling, whose parameters are rate and channels",
                "audio/l16; rate=16000; channels=1",
                Some(RequestAudio::LinearPcm(LinearPcm {
                    sample_rate: 16000,
                    sample_size_bits: 16,
                    channel_count: 1,
                    big_endian: false,
                })),
            ),
            (
                "the x-l16 spelling, at two channels",
                "audio/x-l16; sample-rate=16000; channel-count=2",
                Some(RequestAudio::LinearPcm(LinearPcm {
                    sample_rate: 16000,
                    sample_size_bits: 16,
                    channel_count: 2,
                    big_endian: false,
                })),
            ),
            (
                "a big-endian stream, which says so",
                "audio/lpcm; sample-rate=8000; sample-size-bits=16; channel-count=1; \
                 is-big-endian=true",
                Some(RequestAudio::LinearPcm(LinearPcm {
                    sample_rate: 8000,
                    sample_size_bits: 16,
                    channel_count: 1,
                    big_endian: true,
                })),
            ),
            (
                "the Opus one the member lists",
                "audio/x-cbr-opus-with-preamble;preamble-size=0;bit-rate=256000;\
                 frame-size-milliseconds=4",
                Some(RequestAudio::Opus),
            ),
            ("the text value, which declares no audio", "text/plain; charset=utf-8", None),
            ("an audio value the member does not list", "audio/mpeg", None),
        ];

        for (case, content_type, expected) in rows {
            let actual = request_audio(content_type);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// RULE: what a locale can hear is what it was built with — every sample
    /// utterance with each declared slot value filled in, and each of those
    /// values on its own.
    #[test]
    fn a_locale_hears_the_vocabulary_it_was_built_with() {
        let readings = hearable(&locale());
        for expected in [
            "i would like a chocolate shake",
            "i would like a vanilla shake",
            "i would like a strawberry shake",
            "order a shake",
            "chocolate",
            "vanilla",
            "strawberry",
        ] {
            assert!(
                readings.iter().any(|reading| reading == expected),
                "expected {expected:?} among the readings, got {readings:?}"
            );
        }
        assert!(
            !readings.iter().any(|reading| reading.contains('{')),
            "no reading keeps a slot placeholder, got {readings:?}"
        );
    }

    /// RULE: the transcript is computed from the samples — a payload carrying
    /// one of the readings the locale can hear is heard as THAT reading, across
    /// the declared rates and the whole-utterance and single-value cases, and a
    /// payload carrying no speech is heard as nothing.
    #[test]
    fn the_audio_is_heard_as_what_it_carries() {
        let locale = locale();
        // (case, the words the payload carries, the declared rate)
        let rows: [(&str, &str, u32); 5] = [
            ("a whole utterance", "i would like a strawberry shake", 8000),
            ("another value of the same utterance", "i would like a vanilla shake", 8000),
            ("the utterance that names no slot", "order a shake", 8000),
            ("a one-word answer to a slot prompt", "chocolate", 8000),
            ("the same words at the 16 kHz rate", "order a shake", 16000),
        ];

        for (case, words, rate) in rows {
            let payload = lpcm(words, rate);
            let audio = request_audio(&format!(
                "audio/lpcm; sample-rate={rate}; sample-size-bits=16; channel-count=1; \
                 is-big-endian=false"
            ))
            .expect("the content type declares an encoding");
            let actual = heard(&payload, audio, &locale)
                .unwrap_or_else(|error| panic!("case {case:?}: PCM is read, got {error:?}"));
            assert_eq!(
                actual.as_ref().map(|heard| heard.transcript.as_str()),
                Some(words),
                "case {case:?}: expected {words:?}, got {actual:?}"
            );
            let confidence = actual.map(|heard| heard.confidence).unwrap_or_default();
            assert!(
                (0.0..=1.0).contains(&confidence),
                "case {case:?}: the confidence must be between 0.00 and 1.00, got {confidence}"
            );
        }

        // A signal that was READ and carries no utterance is heard as nothing.
        let silence = vec![0u8; 8000];
        let pcm = request_audio("audio/lpcm").expect("lpcm declares an encoding");
        for (case, payload) in [
            ("silence", silence.as_slice()),
            ("an empty payload", &[][..]),
            ("a payload shorter than one window", &[7u8; 16][..]),
        ] {
            let actual = heard(payload, pcm, &locale)
                .unwrap_or_else(|error| panic!("case {case:?}: PCM is read, got {error:?}"));
            assert!(
                actual.is_none(),
                "case {case:?}: expected nothing to be heard, got {actual:?}"
            );
        }
    }

    /// RULE: audio in a form no samples can be read out of is NOT heard as
    /// silence — it is answered as audio this emulator does not read, so a
    /// caller can tell "nothing was said" from "this encoding is not served".
    #[test]
    fn audio_no_samples_can_be_read_out_of_is_its_own_answer() {
        let locale = locale();
        // (case, the declared requestContentType)
        //
        // The two forms `request_audio` admits and the reader does not: the
        // Opus encoding, whose frames are a codec's and not a layout's, and a
        // PCM sample size none of the listed spellings carries.
        let rows: [(&str, &str); 3] = [
            (
                "the Opus encoding the member lists",
                "audio/x-cbr-opus-with-preamble;preamble-size=0;bit-rate=256000;\
                 frame-size-milliseconds=4",
            ),
            (
                "a 24-bit PCM sample size",
                "audio/lpcm; sample-rate=8000; sample-size-bits=24; channel-count=1",
            ),
            (
                "a 32-bit PCM sample size",
                "audio/l16; rate=16000; channels=1; sample-size-bits=32",
            ),
        ];

        for (case, content_type) in rows {
            let audio =
                request_audio(content_type).expect("the content type declares an encoding");
            let answer = heard(&[1u8, 2, 3, 4], audio, &locale);
            let Err(unreadable) = answer else {
                panic!("case {case:?}: expected audio no samples are read out of, got {answer:?}");
            };
            let message = unreadable.message();
            assert!(
                message.contains("audio/lpcm"),
                "case {case:?}: the refusal names the encodings that ARE read, got {message:?}"
            );
        }
    }

    /// RULE: the placeholders of a sample utterance are read off the utterance
    /// the bot author wrote and each is filled exactly once, so a declared value
    /// that itself looks like a placeholder is just a word: the expansion is
    /// finite whatever a slot type declares.
    #[test]
    fn a_slot_value_that_looks_like_a_placeholder_is_just_a_word() {
        // (case, the values the slot type declares, a reading that must be
        //  offered)
        let rows: [(&str, [&str; 2], &str); 3] = [
            (
                "a value that re-introduces the slot's own placeholder",
                ["{Flavor}", "chocolate"],
                "i would like a {Flavor} shake",
            ),
            (
                "a value that would grow the text on every pass",
                ["big {Flavor}", "vanilla"],
                "i would like a big {Flavor} shake",
            ),
            (
                "a value naming another slot's placeholder",
                ["{Size}", "strawberry"],
                "i would like a {Size} shake",
            ),
        ];

        for (case, values, expected) in rows {
            let mut model = locale();
            let slot_type = model.intents[0].slots[0]
                .slot_type
                .as_mut()
                .expect("the fixture's slot declares a type");
            slot_type.values = values
                .iter()
                .map(|value| ModelSlotTypeValue {
                    value: (*value).to_string(),
                    synonyms: Vec::new(),
                })
                .collect();
            // The expansion TERMINATES: a value carrying a brace fills the slot
            // once and is never re-scanned.
            let readings = hearable(&model);
            assert!(
                readings.iter().any(|reading| reading == expected),
                "case {case:?}: expected {expected:?} among the readings, got {readings:?}"
            );
            assert!(
                readings.len() <= MAX_HEARABLE,
                "case {case:?}: the vocabulary stays bounded, got {}",
                readings.len()
            );
        }
    }

    /// RULE: the placeholders of one sample utterance are its own, read once,
    /// each name once, and at most [`MAX_PLACEHOLDERS`] of them.
    #[test]
    fn the_placeholders_of_an_utterance_are_read_off_the_utterance() {
        // (case, the sample utterance, the placeholder names owed)
        let rows: [(&str, &str, Vec<&str>); 6] = [
            ("an utterance naming no slot", "order a shake", vec![]),
            (
                "one slot",
                "i would like a {Flavor} shake",
                vec!["Flavor"],
            ),
            (
                "two slots, in the order they are written",
                "a {Size} {Flavor} shake",
                vec!["Size", "Flavor"],
            ),
            (
                "the same slot twice, which is one name",
                "{Flavor} or {Flavor}",
                vec!["Flavor"],
            ),
            (
                "an unclosed brace, which names nothing",
                "a {Flavor shake",
                vec![],
            ),
            (
                "more placeholders than are filled",
                "{A} {B} {C} {D} {E} {F}",
                vec!["A", "B", "C", "D"],
            ),
        ];

        for (case, sample, expected) in rows {
            let actual = placeholders_in(sample);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
