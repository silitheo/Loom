package enum LoomAnimationProperty: UInt64 {
    case positionX, positionY, opacity
}

package struct LoomLayerState: Equatable {
    package var positionX: Double
    package var positionY: Double
    package var opacity: Double

    package init(positionX: Double = 0, positionY: Double = 0, opacity: Double = 1) {
        (self.positionX, self.positionY, self.opacity) = (positionX, positionY, opacity)
    }

    package mutating func set(_ property: LoomAnimationProperty, to value: Double) {
        switch property {
        case .positionX: positionX = value
        case .positionY: positionY = value
        case .opacity: opacity = value
        }
    }
}

package final class LoomAnimationLayer {
    weak var timeline: LoomAnimationTimeline?
    package internal(set) var place: UInt64?
    var running = 0
    package internal(set) var presentation: LoomLayerState
    package var isAttached: Bool { timeline != nil }

    init(_ state: LoomLayerState, timeline: LoomAnimationTimeline) {
        var initial = state
        if !initial.positionX.isFinite { initial.positionX = 0 }
        if !initial.positionY.isFinite { initial.positionY = 0 }
        initial.opacity = state.opacity.isFinite ? min(1, max(0, state.opacity)) : 1
        (self.timeline, presentation) = (timeline, initial)
    }

    deinit { if let place { timeline?.forget(place) } }
}
