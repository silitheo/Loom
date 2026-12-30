import CLoomBridge
import Foundation

private let animate: UInt64 = 3

private struct Change {
    let layer: LoomAnimationLayer
    let completion: ((Bool) -> Void)?
    let start: Int
}

private extension [UInt64] {
    mutating func append(_ numbers: (Double, Double, Double, Double)) {
        append(numbers.0.bitPattern)
        append(numbers.1.bitPattern)
        append(numbers.2.bitPattern)
        append(numbers.3.bitPattern)
    }

    mutating func append(_ timing: LoomAnimationTiming) {
        let head: UInt64, parameters: (Double, Double, Double, Double)
        switch timing.kind {
        case let .timing(name):
            head = UInt64(LoomAnimationTiming.presetIndex(name)) << 16
            parameters = (0, 0, 0, 0)
        case let .spring(mass, stiffness, damping, springDuration): (head, parameters) = (1, (mass, stiffness, damping, springDuration))
        case let .bezier(a, b, c, d): (head, parameters) = (2, (a, b, c, d))
        }
        append(head | (timing.hasFiniteParameters ? 1 << 8 : 0))
        append(parameters)
        append(timing.duration.bitPattern)
        append(timing.delay.bitPattern)
    }
}

private struct Clock {
    typealias Entry = (layer: LoomAnimationLayer?, done: ((Bool) -> Void)?)

    let handle = loom_clock_timeline_new()
    var held: [LoomAnimationLayer?] = []
    var running = 0
    var entries: [Entry] = []
    var free: [UInt64] = []
    var spare = LoomAnimationTimeline.Transaction()
    var reply: [UInt64] = []

    static func index(of place: UInt64) -> Int { Int(place & 0xffff_ffff) }

    mutating func letGo(_ layer: LoomAnimationLayer, of timeline: LoomAnimationTimeline?) {
        if layer.running == 0, layer.timeline === timeline, let place = layer.place { held[Self.index(of: place)] = nil }
    }

    mutating func place(of layer: LoomAnimationLayer) -> UInt64 {
        if let place = layer.place { return place }
        step([0, layer.presentation.positionX.bitPattern, layer.presentation.positionY.bitPattern, layer.presentation.opacity.bitPattern], changes: 0)
        layer.place = reply[3]
        if Self.index(of: reply[3]) == held.count { held.append(nil) }
        return reply[3]
    }

    private mutating func token(for entry: Entry) -> UInt64 {
        guard let token = free.popLast() else {
            entries.append(entry)
            return UInt64(entries.count)
        }
        entries[Int(token) - 1] = entry
        return token
    }

    mutating func commit(_ transaction: inout LoomAnimationTimeline.Transaction, at time: Double, to timeline: LoomAnimationTimeline) -> [(entry: Entry, success: Bool)] {
        transaction.words[1] = time.bitPattern
        transaction.words[2] = UInt64(transaction.changes.count)
        let animated = transaction.words[0] == animate
        for change in transaction.changes {
            let layer = change.layer
            if animated || change.completion != nil {
                transaction.words[change.start + 3] = token(for: (animated ? layer : nil, change.completion))
            }
            guard layer.timeline === timeline else { continue }
            let place = place(of: layer)
            transaction.words[change.start] = place
            held[Self.index(of: place)] = layer
            if animated { layer.running += 1 }
        }
        step(transaction.words, changes: transaction.changes.count)
        return takeFinished()
    }

    mutating func step(_ input: [UInt64], changes: Int) {
        let capacity = 4 + 4 * (running + changes)
        if reply.count < capacity { reply = [UInt64](repeating: 0, count: max(capacity, 16)) }
        let answer = loom_clock_timeline_step(handle, input, input.count * 8, &reply, capacity * 8)
        precondition(answer == LOOM_BRIDGE_DONE, "the clock refused a call")
        running = Int(reply[2])
        for at in stride(from: 4, to: 4 + 2 * Int(reply[0]), by: 2) {
            let property = LoomAnimationProperty(rawValue: reply[at] & 0xff)!
            held[Int(reply[at] >> 8)]!.presentation.set(property, to: Double(bitPattern: reply[at + 1]))
        }
    }

    mutating func takeFinished() -> [(entry: Entry, success: Bool)] {
        let first = 4 + 2 * Int(reply[0])
        return (0 ..< Int(reply[1])).map {
            let token = reply[first + 2 * $0]
            var entry: Entry = (nil, nil)
            swap(&entry, &entries[Int(token) - 1])
            free.append(token)
            return (entry, reply[first + 2 * $0 + 1] == 1)
        }
    }
}

package final class LoomAnimationTimeline {
    package struct Transaction {
        fileprivate var changes: [Change] = []
        fileprivate var words: [UInt64] = [2, 0, 0]

        package mutating func set(_ layer: LoomAnimationLayer, _ property: LoomAnimationProperty, to value: Double,
                                 keyframes: (times: [Double], values: [Double])? = nil,
                                 completion: ((Bool) -> Void)? = nil) {
            changes.append(Change(layer: layer, completion: completion, start: words.count))
            words.append(.max)
            words.append(property.rawValue)
            words.append(value.bitPattern)
            words.append(0)
            let count = keyframes.map { max(0, min($0.times.count, $0.values.count) - 2) } ?? 0
            words.append(UInt64(count))
            if let keyframes, count > 0 {
                for i in 1...count {
                    words.append(keyframes.times[i].bitPattern)
                    words.append(keyframes.values[i].bitPattern)
                }
            }
        }
    }

    private var clock = Clock()
    private var released: [UInt64] = []
    private let releasing = NSLock()
    private var delivering = false
    private var pending: [() -> Void] = []

    package init() {}

    deinit { _ = loom_bridge_free(clock.handle) }

    package var hasAnimations: Bool { clock.running > 0 }
    package var clockHandle: UInt64 { clock.handle }
    package var placesMade: Int { clock.held.count }

    package func makeLayer(_ state: LoomLayerState = .init()) -> LoomAnimationLayer {
        LoomAnimationLayer(state, timeline: self)
    }

    package func remove(_ layer: LoomAnimationLayer) {
        guard layer.timeline === self else { return }
        layer.timeline = nil
        guard let place = layer.place else { return }
        giveBackDroppedPlaces()
        clock.step([1, place], changes: 0)
        layer.running = 0
        clock.letGo(layer, of: nil)
        let cancelled = clock.takeFinished().compactMap(\.entry.done)
        let deliver = { for callback in cancelled { callback(false) } }
        if delivering { pending.append(deliver) } else { performDelivery(deliver) }
    }

    package func commit(at time: Double, timing: LoomAnimationTiming? = nil, _ changes: (inout Transaction) -> Void) {
        var transaction = Transaction()
        swap(&transaction, &clock.spare)
        transaction.words.reserveCapacity(15)
        transaction.words[0] = timing == nil ? 2 : animate
        if let timing { transaction.words.append(timing) }
        changes(&transaction)
        if delivering {
            pending.append { [transaction] in
                var transaction = transaction
                self.applyNow(&transaction, at: time)
            }
        } else {
            performDelivery { applyNow(&transaction, at: time) }
        }
    }

    package func advance(to time: Double) { commit(at: time) { _ in } }

    private func performDelivery(_ body: () -> Void) {
        delivering = true
        body()
        var batch: [() -> Void] = []
        while !pending.isEmpty {
            swap(&batch, &pending)
            batch.reverse()
            while let next = batch.popLast() { next() }
        }
        delivering = false
    }

    func forget(_ place: UInt64) {
        releasing.withLock { released.append(place) }
    }

    private func giveBackDroppedPlaces() {
        var dropped: [UInt64] = []
        releasing.withLock { swap(&dropped, &released) }
        for place in dropped { clock.step([1, place], changes: 0) }
    }

    private func applyNow(_ transaction: inout Transaction, at timestamp: Double) {
        giveBackDroppedPlaces()
        let finished = clock.commit(&transaction, at: timestamp, to: self)
        for (entry, _) in finished {
            guard let layer = entry.layer, layer.timeline === self else { continue }
            layer.running -= 1
            clock.letGo(layer, of: self)
        }
        for change in transaction.changes { clock.letGo(change.layer, of: self) }
        if transaction.words.count < 256 {
            transaction.changes.removeAll(keepingCapacity: true)
            transaction.words.removeLast(transaction.words.count - 3)
            swap(&transaction, &clock.spare)
        }
        for (entry, success) in finished { entry.done?(success) }
    }
}
