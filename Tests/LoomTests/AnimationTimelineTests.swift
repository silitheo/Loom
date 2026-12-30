import XCTest
import LoomCoreAnimation

final class AnimationTimelineTests: XCTestCase {
    func testCommitCoalescesEachLayerPropertyAndPresentsOneAtomicBatch() {
        let timeline = LoomAnimationTimeline()
        let first = timeline.makeLayer()
        let second = timeline.makeLayer()
        var discarded = [Bool]()
        timeline.commit(at: 0) {
            $0.set(first, .positionX, to: -100) { finished in
                XCTAssertEqual(first.presentation, LoomLayerState(positionX: 12, opacity: 0.25))
                XCTAssertEqual(second.presentation, LoomLayerState(positionX: 40))
                discarded.append(finished)
            }
            $0.set(second, .positionX, to: 40)
            $0.set(first, .opacity, to: 0.25)
            $0.set(first, .positionX, to: 12)
            XCTAssertEqual(first.presentation, LoomLayerState())
            XCTAssertEqual(second.presentation, LoomLayerState())
        }
        XCTAssertEqual(discarded, [false])
    }
}
