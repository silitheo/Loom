#if DEBUG
@testable import LoomDesktop
@testable import LoomRenderer
import LoomCompiler
import LoomCore
import XCTest

final class WindowWheelTests: XCTestCase {
    private let size = CGSize(width: 300, height: 400)
    private let folder = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appendingPathComponent("../../../../Tests/Fixtures/window-wheel").standardizedFileURL

    func testTheWheelTellsARustPageTheTimeOfItsPictures() throws {
        let screen = try Screen(document: LoomCompiler.compile("Rect()"), title: "", size: size, state: [:])
        var times: [Double] = []
        _ = try film(screen, size, 1, steps: 3) { _ in
            XCTAssertTrue(screen.drawsRustPage)
            times.append(screen.rustPageNow * 60)
        }
        XCTAssertEqual(times.map { $0.rounded() }, [1, 2, 3])
    }

    func testACancelledOrLiftedWheelCanTakeAnotherDirectionOnARustPageAsInSwift() throws {
        let source = """
        ScrollView { VStack(spacing: 0) {
            ScrollView(.horizontal, wheel: "horizontal") { HStack(spacing: 0) { for j in range(12) key j { Rect().fill(j % 2 == 0 ? "#3a86ff" : "#ff006e").frame(width: 60, height: 60) } } }.frame(width: 300, height: 60)
            for i in range(20) key i { Rect().fill(i % 2 == 0 ? "#8338ec" : "#ffbe0b").frame(width: 300, height: 40) }
        } }.frame(width: 300, height: 400)
        """
        let p = CGPoint(x: 150, y: 30), ends: [(Screen) -> Void] = [{ _ in }, { _ = $0.lift() }, { $0.cancelScroll() }]
        func picture(_ end: @escaping (Screen) -> Void) throws -> Data {
            let screen = try Screen(document: LoomCompiler.compile(source), title: "", size: size, state: [:])
            return try film(screen, size, 1, steps: 5) { step in
                XCTAssertTrue(screen.drawsRustPage)
                if step == 1 { screen.scroll(p, dx: -47, dy: 0, precise: true) }
                if step == 2 { end(screen) }
                if step == 3 { screen.scroll(p, dx: 0, dy: -33, precise: true) }
            }
        }
        #if os(macOS)
        let released = "swift-released-mac.png"
        #else
        let released = "swift-released.png"
        #endif
        let swift = try ["swift-held.png", released, released].map { try Data(contentsOf: folder.appendingPathComponent($0)) }
        let rust = try ends.map { try picture($0) }
        XCTAssertTrue(rust == swift)
        XCTAssertNotEqual(rust[0], rust[1])
        XCTAssertEqual(rust[1], rust[2])
    }
}
#endif
