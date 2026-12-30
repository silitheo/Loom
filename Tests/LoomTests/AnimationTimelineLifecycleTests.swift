import LoomCoreAnimation
import XCTest

final class AnimationTimelineLifecycleTests: XCTestCase {
    private let linear = LoomAnimationTiming(kind: .timing("linear"), duration: 1, delay: 0)

    func testRemovedLayerRejectsStaleWritesAfterRecreation() {
        let timeline = LoomAnimationTimeline()
        let old = timeline.makeLayer()
        var cancelled: [Bool] = []
        timeline.commit(at: 0, timing: linear) {
            $0.set(old, .positionY, to: 10) { cancelled.append($0) }
        }
        timeline.remove(old)
        XCTAssertFalse(old.isAttached)
        XCTAssertFalse(timeline.hasAnimations)
        XCTAssertEqual(cancelled, [false])
        let presentation = old.presentation
        let fresh = timeline.makeLayer()
        XCTAssertFalse(old === fresh)
        var stale: [Bool] = []
        timeline.commit(at: 0, timing: linear) {
            $0.set(fresh, .positionY, to: 5)
            $0.set(old, .positionY, to: 99) { stale.append($0) }
        }
        timeline.remove(old)
        timeline.advance(to: 2)
        XCTAssertEqual(cancelled, [false])
        XCTAssertEqual(stale, [false])
        XCTAssertEqual(old.presentation, presentation)
        XCTAssertTrue(fresh.isAttached)
        XCTAssertEqual(fresh.presentation.positionY, 5)
    }

    func testCompletionCanStartAnotherAnimationAtTheSameTime() {
        let timeline = LoomAnimationTimeline()
        let layer = timeline.makeLayer()
        var completions: [Bool] = []
        timeline.commit(at: 0, timing: linear) {
            $0.set(layer, .positionX, to: 4) { finished in
                completions.append(finished)
                XCTAssertEqual(layer.presentation.positionX, 4)
                timeline.commit(at: 1, timing: self.linear) {
                    $0.set(layer, .positionX, to: 8) { completions.append($0) }
                }
            }
        }
        timeline.advance(to: 1)
        XCTAssertEqual(completions, [true])
        XCTAssertEqual(layer.presentation.positionX, 4)
        XCTAssertTrue(timeline.hasAnimations)
        timeline.advance(to: 2)
        XCTAssertEqual(layer.presentation.positionX, 8)
        XCTAssertEqual(completions, [true, true])
        XCTAssertFalse(timeline.hasAnimations)
    }

    func testForeignTimelineCannotWriteOrRemoveLayer() {
        let owner = LoomAnimationTimeline()
        let foreign = LoomAnimationTimeline()
        let other = foreign.makeLayer()
        foreign.commit(at: 0) { $0.set(other, .opacity, to: 0.75) }
        let layer = owner.makeLayer()
        var rejected: [Bool] = []
        owner.commit(at: 0, timing: linear) { $0.set(layer, .opacity, to: 0) }
        XCTAssertEqual(layer.place, other.place)
        foreign.commit(at: 0) { $0.set(layer, .opacity, to: 0.25) { rejected.append($0) } }
        foreign.remove(layer)
        XCTAssertEqual(rejected, [false])
        XCTAssertTrue(layer.isAttached)
        XCTAssertTrue(other.isAttached)
        XCTAssertEqual(other.presentation.opacity, 0.75)
        XCTAssertEqual(layer.presentation.opacity, 1)
        owner.advance(to: 1)
        XCTAssertEqual(layer.presentation.opacity, 0)
    }

    func testCompletionsDrainInOrderAcrossNestedBatches() {
        var seen: [Double] = []
        let timeline = LoomAnimationTimeline()
        let layer = timeline.makeLayer()
        func submit(_ x: Double) {
            timeline.commit(at: x) {
                $0.set(layer, .positionX, to: x) { _ in
                    seen.append(layer.presentation.positionX)
                    if x == 1 { submit(2); submit(3) }
                    if x == 2 { submit(4) }
                }
            }
        }
        submit(1)
        XCTAssertEqual(seen, [1, 2, 3, 4])
        XCTAssertEqual(layer.presentation.positionX, 4)
    }
}
