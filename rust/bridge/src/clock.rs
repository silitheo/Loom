#![forbid(unsafe_code)]

use loom_animation_clock::{
    Change, Frames, Keyframe, Kind, LayerId, LayerState, Output, Preset, Property, Timeline, Timing,
};
use std::sync::{Arc, Mutex, PoisonError};

#[repr(C)]
#[derive(Default)]
pub(crate) struct HostTiming {
    pub points: [f64; 4],
}

#[repr(C)]
#[derive(Default)]
pub(crate) struct ParsedCurve {
    duration: f64,
    delay: f64,
    pub(crate) points: [f64; 4],
    pub(crate) kind: u32,
}

impl ParsedCurve {
    pub(crate) fn timing(timing: loom_motion::Timing) -> Self {
        use loom_motion::{Preset, Timing};
        let kind = match timing {
            Timing::Preset(Preset::Linear) => 1,
            Timing::Preset(Preset::EaseIn) => 2,
            Timing::Preset(Preset::EaseOut) => 3,
            Timing::Preset(Preset::EaseInOut) => 4,
            Timing::Preset(Preset::Default) => 5,
            Timing::Bezier(_) => 6,
        };
        Self { points: timing.control_points(), kind, ..Self::default() }
    }

    fn curve((duration, curve): (f64, Option<loom_motion::Curve>)) -> Self {
        use loom_motion::{CurveKind, Timing};
        let Some(curve) = curve else { return Self { duration, ..Self::default() } };
        let value = match curve.kind {
            CurveKind::Preset(p) => Self::timing(Timing::Preset(p)),
            CurveKind::Bezier(points) => Self::timing(Timing::Bezier(points)),
            CurveKind::Spring { mass, stiffness, damping, spring_duration } => Self {
                points: [mass, stiffness, damping, spring_duration], kind: 7, ..Self::default()
            },
        };
        Self { duration, delay: curve.delay, ..value }
    }

    pub(crate) fn name(bytes: Option<&[u8]>, timing: bool) -> Self {
        let Some(name) = bytes.and_then(|s| str::from_utf8(s).ok()) else { return Self::default() };
        if timing {
            loom_runtime::display::named_timing(name).map(Self::timing).unwrap_or_default()
        } else {
            Self::curve(loom_runtime::display::named_curve(name))
        }
    }

    pub(crate) fn value(bytes: Option<&[u8]>) -> Self {
        let Some(data) = bytes else { return Self::default() };
        loom_runtime::session::packet::page(data, |input| {
            Self::curve(loom_runtime::display::input_curve(input))
        }).unwrap_or_default()
    }

    pub(crate) fn continuing(self, distance: f64, remaining: f64, next: f64) -> Self {
        if self.kind == 0 || distance == 0. || next == 0. || remaining == 0. || ![distance, remaining, next].iter().all(|v| v.is_finite()) {
            return Self::default();
        }
        let [x1, y1, x2, y2] = self.points;
        let progress = 1. - remaining / distance;
        let (mut lo, mut hi) = (0., 1.);
        for _ in 0..28 {
            let t = (lo + hi) * 0.5;
            let u = 1. - t;
            let y = t * (3. * u * (u * y1 + t * y2) + t * t);
            if y < progress { lo = t; } else { hi = t; }
        }
        let t = (lo + hi) * 0.5;
        let u = 1. - t;
        let derivative = |a, b| u * u * a + 2. * u * t * (b - a) + t * t * (1. - b);
        let speed = derivative(y1, y2) / derivative(x1, x2) * distance / next;
        let lead = (1. / 3_f64).min(0.8 / speed.abs());
        Self::bezier([lead, speed * lead, 2. / 3., 1.])
    }

    pub(crate) fn bezier(points: [f64; 4]) -> Self {
        loom_runtime::display::bezier_timing(points).map(Self::timing).unwrap_or_default()
    }
}

const HEADER: usize = 4;
const LAYER: u64 = 0;
const REMOVE: u64 = 1;
const COMMIT: u64 = 2;
const ANIMATE: u64 = 3;
const PRESETS: [Preset; 5] = [
    Preset::Linear,
    Preset::EaseIn,
    Preset::EaseOut,
    Preset::EaseInOut,
    Preset::Default,
];
const PROPERTIES: [Property; 3] = [Property::PositionX, Property::PositionY, Property::Opacity];

struct Continuation {
    layer: LayerId,
    property: Property,
    start: f64,
    shift: f64,
    target: f64,
    motion: loom_render::presentation::Motion,
}

struct Held {
    continuing: Vec<Continuation>,
    timeline: Timeline,
    out: Output,
    changes: Vec<Change>,
}

fn held<R>(handle: u64, work: impl FnOnce(&mut Held) -> R) -> Option<R> {
    crate::with(handle, |state: &Mutex<Held>| {
        work(&mut state.lock().unwrap_or_else(PoisonError::into_inner))
    })
}

struct Words<'a>(std::slice::Iter<'a, [u8; 8]>);

impl Words<'_> {
    fn next(&mut self) -> Option<u64> {
        self.0.next().copied().map(u64::from_le_bytes)
    }

    fn number(&mut self) -> Option<f64> {
        self.next().map(f64::from_bits)
    }

    fn count(&mut self, per: usize) -> Option<usize> {
        let count = usize::try_from(self.next()?).ok()?;
        (count.checked_mul(per)? <= self.0.len()).then_some(count)
    }

    fn layer(&mut self) -> Option<LayerId> {
        let word = self.next()?;
        Some(LayerId::new(word as u32, (word >> 32) as u32))
    }

    fn timing(&mut self) -> Option<Timing> {
        let head = self.next()?;
        let [a, b, c, d] = [
            self.number()?,
            self.number()?,
            self.number()?,
            self.number()?,
        ];
        let kind = match head & 0xff {
            0 => Kind::Timing(*PRESETS.get((head >> 16) as usize)?),
            1 => Kind::Spring {
                mass: a,
                stiffness: b,
                damping: c,
                spring_duration: d,
            },
            2 => Kind::Bezier(a, b, c, d),
            _ => return None,
        };
        Some(Timing::from_parts(
            kind,
            self.number()?,
            self.number()?,
            head >> 8 & 1 == 1,
        ))
    }

    fn frames(&mut self, count: usize) -> Option<Arc<Frames>> {
        let mut keyframes = Vec::with_capacity(count);
        for _ in 0..count {
            keyframes.push(Keyframe {
                time: self.number()?,
                value: self.number()?,
            });
        }
        Some(Arc::new(Frames { keyframes, segments: None }))
    }

    fn change(&mut self, timing: Option<Timing>) -> Option<Change> {
        let layer = self.layer()?;
        let property = *PROPERTIES.get(usize::try_from(self.next()?).ok()?)?;
        let destination = self.number()?;
        let token = self.next()?;
        let count = self.count(2)?;
        let frames = if count == 0 { None } else { Some(self.frames(count)?) };
        Some(Change {
            layer,
            property,
            destination,
            timing,
            frames,
            token: (token != 0).then_some(token),
        })
    }
}

pub(crate) fn create() -> u64 {
    let made = Held {
        continuing: Vec::new(),
        timeline: Timeline::new(),
        out: Output::default(),
        changes: Vec::new(),
    };
    crate::keep(|_| 0, || Some(Mutex::new(made))).id
}

pub(crate) fn words_for(running: usize, changes: usize) -> usize {
    HEADER + 4 * (running + changes)
}

fn property(property: Property) -> u64 {
    PROPERTIES
        .iter()
        .position(|&known| known == property)
        .unwrap_or(0) as u64
}

pub use loom_animation_clock::FiniteTrack;

pub fn window_track(clock: u64, place: u64, axis: u8, count: usize) -> Option<FiniteTrack> {
    held(clock, |state| {
        let timeline = &state.timeline;
        if timeline.running() != count { return None; }
        let layer = LayerId::new(place as u32, (place >> 32) as u32);
        timeline.finite_track(layer, *PROPERTIES.get(axis as usize)?)
    }).flatten()
}

pub fn continue_window_track(clock: u64, place: u64, axis: u8, start: f64, shift: f64, target: f64, motion: loom_render::presentation::Motion) {
    held(clock, |clock| {
        let layer = LayerId::new(place as u32, (place >> 32) as u32);
        let Some(&property) = PROPERTIES.get(axis as usize) else { return };
        clock.continuing.retain(|c| c.layer != layer || c.property != property);
        clock.continuing.push(Continuation { layer, property, start, shift, target, motion });
    });
}

fn layer_word(layer: LayerId) -> u64 {
    u64::from(layer.index()) | u64::from(layer.generation()) << 32
}

fn put(output: &mut [u8], at: usize, word: u64) {
    output[at * 8..at * 8 + 8].copy_from_slice(&word.to_le_bytes());
}

fn write(held: &Held, id: u64, output: &mut [u8]) {
    let Held { timeline, out, .. } = held;
    let head = [
        out.updates.len() as u64,
        out.completions.len() as u64,
        timeline.running() as u64,
        id,
    ];
    for (at, word) in head.into_iter().enumerate() {
        put(output, at, word);
    }
    let mut at = HEADER;
    for update in &out.updates {
        put(
            output,
            at,
            u64::from(update.layer.index()) << 8 | property(update.property),
        );
        put(output, at + 1, update.value.to_bits());
        at += 2;
    }
    for completion in &out.completions {
        put(output, at, completion.token);
        put(output, at + 1, u64::from(completion.finished));
        at += 2;
    }
}

pub(crate) fn step(handle: u64, input: &[u8], output: &mut [u8]) -> bool {
    let (chunks, rest) = input.as_chunks::<8>();
    if !rest.is_empty() {
        return false;
    }
    held(handle, |held| {
        let mut words = Words(chunks.iter());
        let Some(operation) = words.next() else {
            return false;
        };
        held.out.clear();
        let mut id = 0;
        match operation {
            LAYER => {
                let (Some(x), Some(y), Some(opacity)) =
                    (words.number(), words.number(), words.number())
                else {
                    return false;
                };
                if output.len() < HEADER * 8 {
                    return false;
                }
                id = layer_word(held.timeline.make_layer(LayerState {
                    position_x: x,
                    position_y: y,
                    opacity,
                }));
            }
            REMOVE => {
                let Some(layer) = words.layer() else {
                    return false;
                };
                if output.len() < words_for(held.timeline.running(), 0) * 8 {
                    return false;
                }
                held.timeline.remove(layer, &mut held.out);
                held.continuing.retain(|c| c.layer != layer);
            }
            COMMIT | ANIMATE => {
                let (Some(time), Some(count)) = (words.number(), words.count(5)) else {
                    return false;
                };
                if output.len() < words_for(held.timeline.running(), count) * 8 {
                    return false;
                }
                let timing = if operation == ANIMATE {
                    let Some(timing) = words.timing() else { return false };
                    Some(timing)
                } else {
                    None
                };
                match count {
                    0 => held.timeline.advance(time, &mut held.out),
                    1 => {
                        let Some(change) = words.change(timing) else {
                            return false;
                        };
                        held.timeline
                            .commit(time, std::slice::from_ref(&change), &mut held.out);
                    }
                    _ => {
                        held.changes.clear();
                        for _ in 0..count {
                            let Some(change) = words.change(timing) else {
                                held.changes.clear();
                                return false;
                            };
                            held.changes.push(change);
                        }
                        held.timeline.commit(time, &held.changes, &mut held.out);
                        held.changes.clear();
                    }
                }
                held.continuing.retain(|c| {
                    let Some(track) = held.timeline.finite_track(c.layer, c.property) else { return false };
                    if track.start != c.start { return false; }
                    let shown = c.motion.sample(time + c.shift).position - c.target;
                    let value = if c.property == Property::Opacity { shown.clamp(0., 1.) } else { shown };
                    if let Some(update) = held.out.updates.iter_mut().find(|u| u.layer == c.layer && u.property == c.property) {
                        update.value = value;
                    } else {
                        held.out.updates.push(loom_animation_clock::Update { layer: c.layer, property: c.property, value });
                    }
                    true
                });
            }
            _ => return false,
        }
        write(held, id, output);
        true
    }).unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resizing_continues_the_presented_velocity() {
        let mut curve = ParsedCurve::timing(loom_motion::Timing::Preset(loom_motion::Preset::EaseOut));
        let mut distance = 16.;
        for (progress, delta) in [(0.3, 16.), (0.4, 16.), (0.6, -16.), (0.55, -16.)] {
            let y = |x| distance * loom_motion::bezier(curve.points, x);
            let remaining = distance - y(progress);
            let next = remaining + delta;
            let speed = (y(progress + 1e-5) - y(progress - 1e-5)) / 2e-5;
            curve = curve.continuing(distance, remaining, next);
            let initial = next * loom_motion::bezier(curve.points, 1e-5) / 1e-5;
            assert!((initial - speed).abs() < 0.01, "{initial} vs {speed}");
            distance = next;
        }
        assert_eq!(curve.continuing(distance, 0., 16.).kind, 0);
    }

    fn bits(numbers: &[f64]) -> Vec<u64> {
        numbers.iter().map(|number| number.to_bits()).collect()
    }

    fn raw(handle: u64, input: &[u64], length: usize) -> Option<Vec<u64>> {
        let bytes: Vec<u8> = input.iter().flat_map(|word| word.to_le_bytes()).collect();
        let mut output = vec![0xff; length * 8];
        let done = step(handle, &bytes, &mut output);
        let words = output
            .as_chunks::<8>()
            .0
            .iter()
            .copied()
            .map(u64::from_le_bytes);
        done.then(|| words.collect())
    }

    fn step_of(handle: u64, input: &[u64], running: usize, changes: usize) -> Option<Vec<u64>> {
        raw(handle, input, words_for(running, changes))
    }

    fn layer_of(handle: u64) -> u64 {
        let input = [&[LAYER][..], &bits(&[0.0, 0.0, 1.0])].concat();
        step_of(handle, &input, 0, 0).unwrap()[3]
    }

    fn linear() -> Vec<u64> {
        [&[1 << 8][..], &bits(&[0.0, 0.0, 0.0, 0.0, 1.0, 0.0])].concat()
    }

    #[test]
    fn a_commit_and_an_advance_give_what_the_timeline_gives() {
        let handle = create();
        let id = layer_of(handle);
        let mut input = vec![ANIMATE, 0f64.to_bits(), 1];
        input.extend(linear());
        input.extend([id, 0, 10f64.to_bits(), 7, 0]);
        let done = step_of(handle, &input, 1, 1).unwrap();
        assert_eq!(&done[..4], &[0, 0, 1, 0]);
        assert_eq!(done[4], u64::MAX);
        assert_eq!(window_track(handle, id, 0, 1).unwrap().to, 10.0);
        let half = step_of(handle, &[COMMIT, 0.5f64.to_bits(), 0], 1, 0).unwrap();
        assert_eq!(&half[..4], &[1, 0, 1, 0]);
        assert_eq!(f64::from_bits(half[5]), 5.0);
        let end = step_of(handle, &[COMMIT, 2f64.to_bits(), 0], 1, 0).unwrap();
        assert_eq!(
            (end[..4].to_vec(), end[4..8].to_vec()),
            (vec![1, 1, 0, 0], vec![0, 10f64.to_bits(), 7, 1])
        );
        assert!(crate::free(handle));
        assert!(!crate::free(handle));
    }

    #[test]
    fn window_curves_share_the_clock_and_keep_their_own_keyframes() {
        let handle = create();
        let x = layer_of(handle);
        let opacity = layer_of(handle);
        let mut input = vec![ANIMATE, 0, 2];
        input.extend(linear());
        input.extend([x, 0, 20f64.to_bits(), 8, 1]);
        input.extend(bits(&[0.5, 15.0]));
        input.extend([opacity, 2, 0f64.to_bits(), 9, 1]);
        input.extend(bits(&[0.5, 0.25]));
        assert!(step_of(handle, &input[..input.len() - 1], 0, 2).is_none());
        assert!(window_track(handle, x, 0, 1).is_none());
        let reply = step_of(handle, &input, 0, 2).unwrap();
        assert_eq!(&reply[..4], &[0, 0, 2, 0]);
        assert_eq!(window_track(handle, x, 0, 2).unwrap().value(0.5), 15.);
        assert_eq!(window_track(handle, opacity, 2, 2).unwrap().value(0.5), 0.25);
        let half = step_of(handle, &[COMMIT, 0.5f64.to_bits(), 0], 2, 0).unwrap();
        assert_eq!(&half[..8], &[2, 0, 2, 0, 0, 15f64.to_bits(), (1 << 8) | 2, 0.25f64.to_bits()]);
        let end = step_of(handle, &[COMMIT, 1f64.to_bits(), 0], 2, 0).unwrap();
        assert_eq!(&end[..4], &[2, 2, 0, 0]);
        assert_eq!(&end[8..], &[8, 1, 9, 1]);
        assert!(crate::free(handle));
        assert!(step_of(handle, &[REMOVE, x], 0, 0).is_none());
    }

    fn card_fade(handle: u64, layer: u64, time: f64, from: f64, to: f64) -> Vec<u64> {
        let start = [COMMIT, time.to_bits(), 1, layer, 2, from.to_bits(), 0, 0];
        let reply = step_of(handle, &start, 1, 1).unwrap();
        assert_eq!(card_opacity(&reply).unwrap_or(from), from);
        let mut run = vec![ANIMATE, time.to_bits(), 1, (2 << 16) | (1 << 8)];
        run.extend(bits(&[0.0, 0.0, 0.0, 0.0, 0.2, 0.0]));
        run.extend([layer, 2, to.to_bits(), 1, 0]);
        step_of(handle, &run, 1, 1).unwrap()
    }

    fn card_opacity(reply: &[u64]) -> Option<f64> {
        if reply[0] == 0 {
            return None;
        }
        assert_eq!(reply[0], 1);
        assert_eq!(reply[4] & 0xff, 2);
        Some(f64::from_bits(reply[5]))
    }

    fn card_frame(handle: u64, time: f64) -> Vec<u64> {
        step_of(handle, &[COMMIT, time.to_bits(), 0], 1, 0).unwrap()
    }

    #[test]
    fn a_touch_reads_the_reversed_presentation_on_the_host_clock() {
        let handle = create();
        let layer = layer_of(handle);
        card_fade(handle, layer, 3., 1., 0.);
        let track = window_track(handle, layer, 2, 1).unwrap();
        assert!(window_track(handle, layer, 2, 2).is_none());
        let motion = loom_render::presentation::Motion::to(10., 0.4, 1., 0., track.end - 3.).unwrap();
        continue_window_track(handle, layer, 2, track.start, 7., 0., motion);
        let shown = card_opacity(&card_frame(handle, 3.05)).unwrap();
        assert!((shown - motion.sample(10.05).position).abs() < 1e-8);
        card_frame(handle, 5.);
        assert!(window_track(handle, layer, 2, 1).is_none());
        assert!(crate::free(handle));
    }

    #[test]
    fn opening_popover_only_animates_opacity() {
        let handle = create();
        let reply = card_fade(handle, layer_of(handle), 0.0, 0.0, 1.0);
        assert_eq!(card_opacity(&reply).unwrap_or(0.0), 0.0);
        for (time, range, running) in [
            (0.05, 0.01..0.99, 1),
            (0.10, 0.5..0.999, 1),
            (0.25, 1.0..1.01, 0),
        ] {
            let frame = card_frame(handle, time);
            assert!(range.contains(&card_opacity(&frame).unwrap()), "at {time}: {frame:?}");
            assert_eq!(frame[2], running);
        }
        assert!(crate::free(handle));
    }

    #[test]
    fn closing_popover_fades_in_place_until_the_completion() {
        let handle = create();
        let reply = card_fade(handle, layer_of(handle), 1.0, 1.0, 0.0);
        assert_eq!(reply[2], 1);
        for time in [1.0, 1.05, 1.10, 1.15] {
            let frame = card_frame(handle, time);
            assert_eq!(&frame[1..3], &[0, 1]);
            assert!(card_opacity(&frame).unwrap_or(1.0) > 0.0);
        }
        let end = card_frame(handle, 1.26);
        assert_eq!(card_opacity(&end), Some(0.0));
        assert_eq!(&end[1..3], &[1, 0]);
        assert_eq!(&end[6..8], &[1, 1]);
        assert!(crate::free(handle));
    }

    #[test]
    fn reversing_a_popover_fade_starts_from_the_shown_opacity() {
        let handle = create();
        let layer = layer_of(handle);
        card_fade(handle, layer, 0.0, 0.0, 1.0);
        let shown = card_opacity(&card_frame(handle, 0.05)).unwrap();
        let reverse = card_fade(handle, layer, 0.05, shown, 0.0);
        assert!((card_opacity(&reverse).unwrap_or(shown) - shown).abs() <= 0.004);
        assert!(card_opacity(&card_frame(handle, 0.10)).unwrap() < shown);
        assert!(crate::free(handle));
    }

    #[test]
    fn a_short_buffer_a_broken_call_and_an_unknown_timeline_change_nothing() {
        let handle = create();
        let id = layer_of(handle);
        assert!(step_of(handle, &[], 1, 0).is_none());
        assert!(step_of(handle, &[9], 1, 0).is_none());
        assert!(step_of(handle, &[COMMIT, 0f64.to_bits(), 1, id, 0], 1, 1).is_none());
        assert!(step_of(handle, &[COMMIT, 0f64.to_bits(), u64::MAX], 1, 0).is_none());
        assert!(raw(handle, &[COMMIT, 0f64.to_bits(), 0], 3).is_none());
        assert!(step_of(u64::MAX, &[COMMIT, 0f64.to_bits(), 0], 1, 0).is_none());
        let other = crate::keep(|_| 0, || Some(0u64)).id;
        assert!(step_of(other, &[REMOVE, id], 0, 0).is_none());
        assert!(crate::free(other));
        let again = step_of(handle, &[COMMIT, 0f64.to_bits(), 0], 1, 0).unwrap();
        assert_eq!(&again[..4], &[0, 0, 0, 0]);
        let gone = step_of(handle, &[REMOVE, id], 1, 0).unwrap();
        assert_eq!(&gone[..4], &[0, 0, 0, 0]);
        assert_eq!(layer_of(handle) & 0xffff_ffff, 0);
        crate::free(handle);
    }

    #[test]
    fn a_timeline_made_on_one_thread_runs_on_any_other() {
        let handle = std::thread::spawn(create).join().unwrap();
        let id = layer_of(handle);
        let other = std::thread::spawn(move || {
            assert!(step_of(handle, &[REMOVE, id], 0, 0).is_some());
            assert!(crate::free(handle));
            create()
        })
        .join()
        .unwrap();
        assert!(!crate::free(handle));
        assert!(other != handle);
        assert!(crate::free(other));
    }
}
