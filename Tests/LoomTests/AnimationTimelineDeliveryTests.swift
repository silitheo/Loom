import LoomCoreAnimation
import XCTest

final class AnimationTimelineDeliveryTests: XCTestCase {
    private let linear = LoomAnimationTiming(kind: .timing("linear"), duration: 1, delay: 0)

    func testSubmissionsWaitForEverySiblingCompletion() {
        var events: [String] = []
        let timeline = LoomAnimationTimeline()
        let layer = timeline.makeLayer()
        timeline.commit(at: 0) {
            $0.set(layer, .positionX, to: 1) { finished in
                XCTAssertTrue(finished)
                XCTAssertEqual(layer.presentation, LoomLayerState(positionX: 1, opacity: 0))
                events.append("first")
                timeline.commit(at: 1) {
                    $0.set(layer, .positionX, to: 2) { _ in
                        XCTAssertEqual(layer.presentation.positionX, 2)
                        events.append("queued first")
                    }
                }
            }
            $0.set(layer, .opacity, to: 0) { finished in
                XCTAssertTrue(finished)
                XCTAssertEqual(layer.presentation.positionX, 1)
                events.append("second")
                timeline.commit(at: 2) {
                    $0.set(layer, .positionX, to: 3) { _ in events.append("queued second") }
                }
            }
        }
        XCTAssertEqual(events, ["first", "second", "queued first", "queued second"])
        XCTAssertEqual(layer.presentation.positionX, 3)
    }

    func testRemovalDetachesImmediatelyAndQueuesCancellationsTogether() {
        var events: [String] = []
        let timeline = LoomAnimationTimeline()
        let old = timeline.makeLayer()
        let fresh = timeline.makeLayer()
        timeline.commit(at: 0, timing: linear) {
            $0.set(old, .positionX, to: 10) { finished in
                XCTAssertFalse(finished)
                events.append("cancel x")
                timeline.commit(at: 1) { $0.set(fresh, .positionX, to: 20) { _ in events.append("fresh") } }
            }
            $0.set(old, .positionY, to: 10) { finished in
                XCTAssertFalse(finished)
                events.append("cancel y")
            }
        }
        timeline.commit(at: 0) {
            $0.set(fresh, .opacity, to: 1) { _ in
                timeline.remove(old)
                timeline.remove(old)
                XCTAssertFalse(old.isAttached)
                XCTAssertFalse(timeline.hasAnimations)
                timeline.commit(at: 1) {
                    $0.set(old, .positionX, to: 99) { finished in
                        XCTAssertFalse(finished)
                        events.append("stale")
                    }
                }
                events.append("removed")
            }
        }
        timeline.advance(to: 2)
        XCTAssertEqual(events, ["removed", "cancel x", "cancel y", "stale", "fresh"])
        XCTAssertEqual(old.presentation, LoomLayerState())
        XCTAssertEqual(fresh.presentation.positionX, 20)
    }

    func testRemovalDuringCompletionRejectsEarlierQueuedWriteBeforeCancellation() {
        let timeline = LoomAnimationTimeline()
        let old = timeline.makeLayer()
        let trigger = timeline.makeLayer()
        var events: [String] = []
        timeline.commit(at: 0, timing: linear) {
            $0.set(old, .positionY, to: 5) { finished in
                XCTAssertFalse(finished)
                events.append("cancelled")
            }
        }
        timeline.commit(at: 0) {
            $0.set(trigger, .positionX, to: 1) { _ in
                timeline.commit(at: 1) {
                    events.append("built")
                    $0.set(old, .positionY, to: 9) { finished in
                        XCTAssertFalse(finished)
                        events.append("rejected")
                    }
                }
                timeline.remove(old)
                XCTAssertFalse(old.isAttached)
                XCTAssertFalse(timeline.hasAnimations)
                events.append("removed")
            }
            $0.set(trigger, .positionY, to: 1) { _ in events.append("sibling") }
        }
        XCTAssertEqual(events, ["built", "removed", "sibling", "rejected", "cancelled"])
        XCTAssertEqual(old.presentation.positionY, 0)
    }

    func testRetargetCancellationCannotAdvanceThroughReplacementCompletionGroup() {
        let timeline = LoomAnimationTimeline()
        let layer = timeline.makeLayer()
        var events: [String] = []
        timeline.commit(at: 0, timing: linear) {
            $0.set(layer, .positionX, to: 10) { finished in
                XCTAssertFalse(finished)
                events.append("interrupted")
                timeline.advance(to: 1.5)
            }
        }
        timeline.commit(at: 0.5, timing: linear) {
            $0.set(layer, .positionX, to: 20) { finished in
                XCTAssertTrue(finished)
                events.append("finished")
            }
            $0.set(layer, .opacity, to: 1) { _ in
                XCTAssertEqual(layer.presentation.positionX, 5)
                events.append("unchanged")
            }
        }
        XCTAssertEqual(events, ["interrupted", "unchanged", "finished"])
        XCTAssertEqual(layer.presentation.positionX, 20)
        XCTAssertFalse(timeline.hasAnimations)
    }

    func testInvalidAndUnchangedFollowUpsDoNotNestCallbacks() {
        let timeline = LoomAnimationTimeline()
        let layer = timeline.makeLayer()
        var depth = 0
        var peak = 0
        var calls = 0
        func submit(_ index: Int) {
            let valid = index.isMultiple(of: 2)
            timeline.commit(at: valid ? 0 : .nan) {
                $0.set(layer, .opacity, to: 1) { finished in
                    XCTAssertEqual(finished, valid)
                    depth += 1
                    peak = max(peak, depth)
                    calls += 1
                    if index < 10_000 && depth < 32 { submit(index + 1) }
                    depth -= 1
                }
            }
        }
        submit(0)
        XCTAssertEqual(peak, 1)
        XCTAssertEqual(calls, 10_001)
    }

    func testConsumedTransactionReleasesCapturesBeforeNextCompletion() {
        final class Owner {}
        weak var owner: Owner?
        let timeline = LoomAnimationTimeline()
        let layer = timeline.makeLayer()
        timeline.commit(at: 0) {
            $0.set(layer, .positionX, to: 1) { _ in
                let capture = Owner()
                owner = capture
                timeline.commit(at: 1) {
                    $0.set(layer, .positionX, to: 2) { _ in XCTAssertTrue(owner === capture) }
                }
                timeline.commit(at: 2) {
                    $0.set(layer, .positionX, to: 3) { _ in XCTAssertNil(owner) }
                }
            }
        }
        XCTAssertEqual(layer.presentation.positionX, 3)
    }
}
