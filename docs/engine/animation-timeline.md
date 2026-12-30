# Portable window animation timeline

`LoomHostMotion` owns one clock for the portable window. The host supplies
timestamps in seconds. [The Rust timeline](../../rust/animation-clock/src/timeline.rs)
keeps the destinations, samples the tracks and reports presentation changes
and completions. [LoomCoreAnimation](core-animation.md) keeps the Swift
owners of running tracks and delivers their completions.

## Writers

- `LoomHostView.travel` starts a slide from the current offset or a fade
  from the current opacity. A slide submits both axes together. The axis
  that determines the end carries the completion and comes last.
- `LoomWindowCurves` submits the changing channels of a layer together.
  The first value is the initial presentation and the last is the target.
  The intervening times and values are the keyframes for that channel.
  The desktop host reads each finite track by clock, layer and axis.

Each batch sends its timing once. A named curve, cubic Bézier or spring maps
elapsed time to progress before Rust interpolates the intermediate values.
Opacity stays in 0...1. A spring can overshoot a position or cross the same
key more than once. The track ends at the end of its duration, even when
it reaches the destination earlier.

## Lifetime and delivery

- Serialize changes on the render loop. Advance the clock while there are
  active tracks. Earlier timestamps clamp to the latest time. At interruption
  the new track starts at the old presentation sampled at the commit time.
- A layer receives a slot on its first submission. Its generation travels
  with the slot. Removing it detaches it immediately, cancels running tracks
  and prevents queued writes from reaching a replacement in the same slot.
  A layer dropped on another thread returns its slot on the render loop.
- The last write to a property wins. The clock applies every presentation
  change in the batch before delivering any completion. Completion receives
  `true` for success and `false` for cancellation, supersession or bad input.
- A completion can submit another change or advance the clock. The builder
  runs immediately. The host drains submissions and cancellation callbacks
  in order after the current group, before the outermost call returns.
