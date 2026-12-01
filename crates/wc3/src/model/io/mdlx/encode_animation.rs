//! Native clock restrictions applied only when exporting logical curves.
use super::animation::Value;
use crate::model::conversion::{Context, Error};
use crate::model::error::Location;
use crate::model::formats::mdlx::{
    animation::{TangentKeyframe, Track as NativeTrack, TrackValue, ValueKeyframe},
    Animatable,
};
use crate::model::profiles::Mdlx;
use crate::model::PropertyValue;
use crate::model::{
    AnimationId, ClipId, ClockId, CurveDomain, Interpolation, Model, Property, Time, TimeSource,
    ValueSlot,
};
use std::collections::{BTreeMap, HashSet};

/// A selection of authored programs and the source interval it contributes to the native clock.
/// An absent interval retains an existing shared ordinary timeline verbatim.
pub(super) struct AnimationSpan {
    pub selections: Vec<AnimationId>,
    interval: Option<(Time, Time)>,
    offset_millis: i64,
}
impl AnimationSpan {
    pub fn contains(&self, time: Time) -> bool {
        self.interval
            .is_none_or(|(start, end)| start <= time && time <= end)
    }
    pub fn frame(
        &self,
        time: Time,
        clock: TimeSource,
        context: &mut Context,
        path: &Location,
    ) -> Result<i32, Error> {
        let offset = if clock == TimeSource::Animation {
            self.offset_millis
        } else {
            0
        };
        frame_at(time.as_seconds(), offset, context, path)
    }
}
/// Native MDLX sequences index one absolute ordinary key timeline. Allocate disjoint inclusive
/// windows when separate source programs select independent overlapping timelines. Preserve a
/// shared source timeline (including overlapping native sequences) when every selection agrees
/// and each property has one authored track.
pub(super) struct Timeline {
    pub sequences: BTreeMap<ClipId, [u32; 2]>,
    pub spans: Vec<AnimationSpan>,
}
impl Timeline {
    pub fn new(model: &Model<'_, Mdlx>, context: &mut Context) -> Result<Self, Error> {
        let path = Location::new().field("clip").field("interval");
        let selections = |local: &[AnimationId]| {
            let mut ids = model.global_animations().to_vec();
            ids.extend_from_slice(local);
            ids
        };
        let mut pending = Vec::new();
        for (id, clip) in model.clips() {
            let start = clip.source_start;
            let end = Time::seconds(start.as_seconds() + clip.duration().as_seconds())?;
            let range = [
                unsigned_frame(start.as_seconds(), context, &path)?,
                unsigned_frame(end.as_seconds(), context, &path)?,
            ];
            pending.push((id, range, (start, end), selections(&clip.animations)));
        }
        let uniform = pending.first().is_none_or(|(_, _, _, first)| {
            let mut targets = HashSet::new();
            pending.iter().all(|(_, _, _, other)| other == first)
                && model
                    .animation_tracks(first)
                    .all(|track| targets.insert(track.target()))
        });
        let mut sequences = BTreeMap::new();
        if uniform {
            let selection = pending
                .first()
                .map(|(_, _, _, first)| first.clone())
                .unwrap_or_else(|| {
                    let mut ids = model.global_animations().to_vec();
                    ids.extend(model.animations().iter().map(|(id, _)| id));
                    // A clip-less model has no explicit selection; retain the existing all-program fallback.
                    let mut seen = HashSet::new();
                    ids.retain(|id| seen.insert(*id));
                    ids
                });
            for (id, range, _, _) in pending {
                sequences.insert(id, range);
            }
            return Ok(Self {
                sequences,
                spans: vec![AnimationSpan {
                    selections: selection,
                    interval: None,
                    offset_millis: 0,
                }],
            });
        }
        let mut cursor = u64::from(
            pending
                .iter()
                .map(|(_, range, _, _)| range[1])
                .max()
                .unwrap_or(0),
        ) + 1;
        let mut spans = Vec::new();
        for (id, source, interval, selection) in pending {
            let mut range = source;
            if sequences
                .values()
                .any(|other: &[u32; 2]| range[0] <= other[1] && other[0] <= range[1])
            {
                let end = cursor + u64::from(source[1] - source[0]);
                if end > i32::MAX as u64 {
                    return Err(Error::requirement(
                        path.clone(),
                        "independent clip windows exceed the signed native key timeline",
                    ));
                }
                range = [cursor as u32, end as u32];
                cursor = end + 1;
            }
            sequences.insert(id, range);
            spans.push(AnimationSpan {
                selections: selection,
                interval: Some(interval),
                offset_millis: i64::from(range[0]) - i64::from(source[0]),
            });
        }
        Ok(Self { sequences, spans })
    }
}

type NativeKey<T> = (T, Option<T>, Option<T>);
pub(super) struct Encoder<'a, 'b, 'c> {
    pub model: &'b Model<'a, Mdlx>,
    pub globals: BTreeMap<ClockId, u32>,
    pub timeline: Timeline,
    pub context: &'c mut Context,
    pub used: HashSet<(ValueSlot, &'static str)>,
}
impl Encoder<'_, '_, '_> {
    pub fn constant<U: PropertyValue>(&self, slot: Property<U>) -> U {
        *self.model.values().get(slot).expect("validated slot")
    }
    pub fn optional<T: TrackValue + PartialEq, U: Value>(
        &mut self,
        slot: Property<U>,
        map: impl Fn(U) -> Result<T, Error> + Clone,
        identity: T,
        path: &Location,
    ) -> Result<Option<NativeTrack<'static, T>>, Error> {
        let value = map(self.constant(slot))?;
        if let Some(track) = self.track(&slot, map, path)? {
            // Optional native fields have no separate authored default. Independent
            // windows receive rest keys in target_maps, but a preserved overlapping
            // native timeline must not silently substitute the format's identity.
            if value != identity && track.global_sequence_id().is_none() {
                let covered = |range: &[u32; 2]| {
                    let inside = |frame: i32| {
                        u32::try_from(frame)
                            .is_ok_and(|frame| (range[0]..=range[1]).contains(&frame))
                    };
                    if let Some(keys) = track.step_keys().or_else(|| track.linear_keys()) {
                        keys.iter().any(|key| inside(key.frame))
                    } else if let Some(keys) = track.hermite_keys().or_else(|| track.bezier_keys())
                    {
                        keys.iter().any(|key| inside(key.frame))
                    } else {
                        false
                    }
                };
                if !self.timeline.sequences.values().all(covered) {
                    self.context.unsupported(path.clone(), "Warcraft III cannot retain a nonidentity optional rest value in a keyless interval on the preserved shared timeline")?;
                }
            }
            return Ok(Some(track));
        }
        if value == identity {
            return Ok(None);
        }
        // A constant represented as a single frame-zero key is invisible to clips
        // whose intervals begin later. Put one stepped constant in every interval.
        let mut frames: Vec<_> = self
            .timeline
            .sequences
            .values()
            .map(|range| range[0])
            .collect();
        if frames.is_empty() {
            frames.push(0);
        }
        frames.sort_unstable();
        frames.dedup();
        let keys = frames
            .into_iter()
            .map(|frame| {
                let frame = i32::try_from(frame).map_err(|_| {
                    Error::requirement(
                        path.clone(),
                        "constant key exceeds the signed native millisecond range",
                    )
                })?;
                Ok(ValueKeyframe { frame, value })
            })
            .collect::<Result<Vec<_>, Error>>()?;
        NativeTrack::step(keys, None)
            .map(Some)
            .map_err(|error| Error::from_source(path.clone(), error))
    }
    pub fn audit(&mut self) -> Result<(), Error> {
        let model = self.model;
        for channel in model.tracks() {
            if !self
                .used
                .iter()
                .any(|(target, _)| *target == channel.target())
            {
                self.context.unsupported(
                    Location::new().field("animation").field("target"),
                    format!(
                        "Warcraft III has no output binding for {:?}",
                        channel.target()
                    ),
                )?;
            }
        }
        Ok(())
    }
    pub fn value<T, U>(
        &mut self,
        source: &Property<U>,
        map: impl Fn(U) -> Result<T, Error> + Clone,
        path: &Location,
    ) -> Result<Animatable<'static, T>, Error>
    where
        T: TrackValue,
        U: Value,
    {
        let value = map(*self.model.values().get(*source).expect("validated slot"))?;
        let property = source;
        Ok(match self.track(property, map, path)? {
            Some(track) => Animatable::Both { value, track },
            None => Animatable::Static(value),
        })
    }
    pub fn track<T, U>(
        &mut self,
        binding: &Property<U>,
        map: impl Fn(U) -> Result<T, Error> + Clone,
        path: &Location,
    ) -> Result<Option<NativeTrack<'static, T>>, Error>
    where
        T: TrackValue,
        U: Value,
    {
        self.target(&binding.slot(), map, path)
    }
    pub fn target<T, U>(
        &mut self,
        property: &ValueSlot,
        map: impl Fn(U) -> Result<T, Error> + Clone,
        path: &Location,
    ) -> Result<Option<NativeTrack<'static, T>>, Error>
    where
        T: TrackValue,
        U: Value,
    {
        let tangent_map = map.clone();
        self.target_maps(property, map, move |value, _| tangent_map(value), path)
    }
    pub fn target_maps<T, U>(
        &mut self,
        property: &ValueSlot,
        map: impl Fn(U) -> Result<T, Error> + Clone,
        tangent_map: impl Fn(U, Interpolation) -> Result<T, Error> + Clone,
        path: &Location,
    ) -> Result<Option<NativeTrack<'static, T>>, Error>
    where
        T: TrackValue,
        U: Value,
    {
        self.used.insert((*property, U::kind()));
        let mut keys = BTreeMap::<i32, Vec<NativeKey<T>>>::new();
        let mut behavior = None;
        let mut chosen = Vec::new();
        for span in &self.timeline.spans {
            let candidate =
                self.model
                    .animation_tracks(&span.selections)
                    .rev()
                    .filter_map(U::track)
                    .find(|track| {
                        track.target.slot() == *property
                            && track.curve.times().iter().any(|time| {
                                track.clock != TimeSource::Animation || span.contains(time)
                            })
                    });
            if let Some(track) = candidate {
                // The evaluator selects the last matching non-empty property track. An earlier
                // curve cannot contribute outside its own clip or override the later one.
                chosen.push(Some((track, span)));
            } else {
                chosen.push(None);
            }
        }
        if self
            .timeline
            .spans
            .iter()
            .any(|span| span.interval.is_some())
        {
            let shared = chosen
                .iter()
                .flatten()
                .find(|(track, _)| track.clock != TimeSource::Animation);
            if let Some((shared, _)) = shared {
                if !chosen.iter().all(|selection| {
                    selection.is_some_and(|(track, _)| std::ptr::eq(track, *shared))
                }) {
                    self.context.unsupported(path.clone(), "Warcraft III cannot activate a shared-clock property in only some clips, or combine different shared/ordinary programs")?;
                }
            }
        }
        let default_slot = chosen
            .iter()
            .flatten()
            .next()
            .map(|(track, _)| track.target);
        let missing: Vec<_> = chosen
            .iter()
            .zip(&self.timeline.spans)
            .filter_map(|(selection, span)| selection.is_none().then_some(span))
            .collect();
        for (track, span) in chosen.into_iter().flatten() {
            let mode = track.curve.interpolation();
            if U::Domain::SUPPORTS_ROTATION
                && matches!(mode, Interpolation::Hermite | Interpolation::Bezier)
                && !track.curve.uses_spherical_controls()
            {
                self.context.unsupported(path.clone(), "Warcraft III rotation splines require spherical controls; component splines cannot be encoded faithfully")?;
                continue;
            }
            let global = match track.clock {
                TimeSource::Animation => None,
                TimeSource::Shared(id) => Some(*self.globals.get(&id).ok_or_else(|| {
                    Error::requirement(path.clone(), "shared clock does not exist")
                })?),
            };
            if behavior.is_some_and(|old| old != (mode, global)) {
                self.context.unsupported(path.clone(), "Warcraft III cannot combine different interpolation or evaluation clocks in one property")?;
                continue;
            }
            behavior = Some((mode, global));
            let mut track_keys = BTreeMap::<i32, Vec<NativeKey<T>>>::new();
            for index in 0..track.curve.times().len() {
                let time = track.curve.times().get(index).expect("checked key index");
                if track.clock == TimeSource::Animation && !span.contains(time) {
                    continue;
                }
                let frame = span.frame(time, track.clock, self.context, path)?;
                let value = map(track
                    .curve
                    .values()
                    .get(index)
                    .expect("checked value index"))?;
                let incoming = track
                    .curve
                    .incoming_value(index)
                    .map(|value| tangent_map(value, mode))
                    .transpose()?;
                let outgoing = track
                    .curve
                    .outgoing_value(index)
                    .map(|value| tangent_map(value, mode))
                    .transpose()?;
                let key = (value, incoming, outgoing);
                track_keys.entry(frame).or_default().push(key);
            }
            for (frame, frame_keys) in track_keys {
                if keys.get(&frame).is_some_and(|old| *old != frame_keys) {
                    self.context.unsupported(path.clone(), "clip curves assign conflicting coincident values or tangents at one native frame")?;
                }
                keys.insert(frame, frame_keys);
            }
        }
        let Some((interpolation, global)) = behavior else {
            return Ok(None);
        };
        // A native optional transform track has no separate animated rest value. For
        // independent windows without a selected curve, materialize the authored constant
        // once inside that window. A single key samples constantly over the whole clip.
        if global.is_none() && missing.iter().any(|span| span.interval.is_some()) {
            if let Some(slot) = default_slot {
                let value = map(self.constant(slot))?;
                for span in missing {
                    if let Some((start, _)) = span.interval {
                        let frame = span.frame(start, TimeSource::Animation, self.context, path)?;
                        keys.insert(frame, vec![(value, Some(value), Some(value))]);
                    }
                }
            }
        }
        let plain = || {
            keys.iter()
                .flat_map(|(frame, entries)| {
                    entries.iter().map(move |(value, _, _)| ValueKeyframe {
                        frame: *frame,
                        value: *value,
                    })
                })
                .collect::<Vec<_>>()
        };
        let spline = || {
            keys.iter()
                .flat_map(|(frame, entries)| {
                    entries
                        .iter()
                        .map(move |(value, incoming, outgoing)| TangentKeyframe {
                            frame: *frame,
                            value: *value,
                            in_tangent: incoming.unwrap_or(*value),
                            out_tangent: outgoing.unwrap_or(*value),
                        })
                })
                .collect::<Vec<_>>()
        };
        let track = match interpolation {
            Interpolation::Step => NativeTrack::step(plain(), global),
            Interpolation::Linear => NativeTrack::linear(plain(), global),
            Interpolation::Hermite => NativeTrack::hermite(spline(), global),
            Interpolation::Bezier => NativeTrack::bezier(spline(), global),
            Interpolation::Tcb | Interpolation::Slerp | Interpolation::Nlerp => {
                return Err(Error::requirement(
                    path.clone(),
                    "Warcraft III tracks cannot encode explicit TCB, SLERP or NLERP directives",
                ));
            }
        }
        .map_err(|error| Error::from_source(path.clone(), error))?;
        Ok(Some(track))
    }
}
fn milliseconds(seconds: f64, context: &mut Context, path: &Location) -> Result<f64, Error> {
    let value = seconds * 1000.;
    let rounded = value.round();
    if !value.is_finite() {
        return Err(Error::requirement(
            path.clone(),
            "time exceeds the finite native millisecond range",
        ));
    }
    let difference = (value - rounded).abs();
    if difference > f64::EPSILON * value.abs().max(1.) * 8. {
        context.approximate(
            || path.clone(),
            (difference / 1000.) as f32,
            "time rounded to Warcraft III milliseconds",
        )?;
    }
    Ok(rounded)
}
fn frame_at(
    seconds: f64,
    offset_millis: i64,
    context: &mut Context,
    path: &Location,
) -> Result<i32, Error> {
    let value = milliseconds(seconds, context, path)? + offset_millis as f64;
    if value < f64::from(i32::MIN) || value > f64::from(i32::MAX) {
        return Err(Error::requirement(
            path.clone(),
            "key time exceeds the signed native millisecond range",
        ));
    }
    Ok(value as i32)
}
pub(super) fn unsigned_frame(
    seconds: f64,
    context: &mut Context,
    path: &Location,
) -> Result<u32, Error> {
    let value = seconds * 1000.;
    let rounded = value.round();
    if !value.is_finite() || rounded < 0. || rounded > f64::from(u32::MAX) {
        return Err(Error::requirement(
            path.clone(),
            "duration or interval exceeds the unsigned native millisecond range",
        ));
    }
    let difference = (value - rounded).abs();
    if difference > f64::EPSILON * value.abs().max(1.) * 8. {
        context.approximate(
            || path.clone(),
            (difference / 1000.) as f32,
            "time rounded to Warcraft III milliseconds",
        )?;
    }
    Ok(rounded as u32)
}
