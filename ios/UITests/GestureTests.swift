import XCTest

/// Real fingers on the running app; the pictures are kept in the test report.
final class GestureTests: XCTestCase {
    private func keep(_ name: String) -> Data {
        let shot = XCUIScreen.main.screenshot()
        let attachment = XCTAttachment(screenshot: shot)
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        return shot.pngRepresentation
    }

    func testPinchAndOpen() {
        let app = XCUIApplication()
        app.launch()
        let page = app.webViews.firstMatch
        XCTAssertTrue(page.waitForExistence(timeout: 60))
        sleep(15)
        let start = keep("start")
        page.pinch(withScale: 2, velocity: 1)
        sleep(2)
        XCTAssertNotEqual(start, keep("pinched"))
        page.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0)).withOffset(CGVector(dx: 24, dy: 14)).tap()
        sleep(2)
        _ = keep("file menu")
        page.coordinate(withNormalizedOffset: CGVector(dx: 0, dy: 0)).withOffset(CGVector(dx: 40, dy: 48)).tap()
        sleep(4)
        _ = keep("open")
        XCTAssertEqual(app.state, .runningForeground)
    }
}
