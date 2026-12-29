import XCTest

/// Goes through the app with the host in crates/mobile/examples/test-host.rs. build.sh compares what that one saw.
final class UITests: XCTestCase {
    private func picture(_ name: String) {
        let a = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        a.name = name
        a.lifetime = .keepAlways
        add(a)
    }

    func testConnectTouchAndType() {
        continueAfterFailure = false
        let app = XCUIApplication()
        app.launch()
        picture("empty")
        app.buttons["Settings"].tap()
        XCTAssert(app.buttons["Done"].waitForExistence(timeout: 5))
        picture("settings")
        app.swipeUp()
        app.switches["Show statistics"].switches.firstMatch.tap()
        app.buttons["Done"].tap()

        app.buttons["Add"].tap()
        let address = app.textFields["Address, such as office or 192.168.1.20"]
        XCTAssert(address.waitForExistence(timeout: 5))
        address.tap()
        address.typeText("127.0.0.1")
        app.textFields["Name (optional)"].tap()
        app.textFields["Name (optional)"].typeText("Film")
        app.buttons["Save"].tap()
        XCTAssert(app.staticTexts["Film"].waitForExistence(timeout: 5))
        picture("list")
        app.staticTexts["Film"].tap()

        XCTAssert(app.buttons["Connect"].waitForExistence(timeout: 10))
        picture("trust")
        app.buttons["Connect"].tap()
        // A wrong password first.
        for password in ["wrong", "test"] {
            let field = app.secureTextFields["Password"]
            XCTAssert(field.waitForExistence(timeout: 10))
            if password == "wrong" {
                app.textFields["User"].tap()
                app.textFields["User"].typeText("test")
            } else {
                XCTAssert(app.staticTexts.containing(NSPredicate(format: "label CONTAINS 'wrong'")).firstMatch.waitForExistence(timeout: 5))
                picture("wrong")
            }
            field.tap()
            field.typeText(password)
            app.buttons["Log in"].tap()
        }
        XCTAssert(app.buttons["Menu"].waitForExistence(timeout: 10))
        sleep(2)
        picture("desktop")

        let desktop = app.descendants(matching: .any)["desktop"].firstMatch
        desktop.coordinate(withNormalizedOffset: CGVector(dx: 0.3, dy: 0.6))
            .press(forDuration: 0.02, thenDragTo: desktop.coordinate(withNormalizedOffset: CGVector(dx: 0.45, dy: 0.55)), withVelocity: .slow, thenHoldForDuration: 0)
        desktop.tap()
        sleep(1)
        picture("moved")
        desktop.twoFingerTap()
        sleep(1)
        app.buttons["Menu"].tap()
        picture("menu")
        app.buttons["Keyboard"].tap()
        sleep(2)
        picture("keyboard")
        app.typeText("Hi")
        app.buttons["Menu"].tap()
        app.buttons["Keyboard"].tap()
        sleep(1)
        XCUIDevice.shared.orientation = .landscapeLeft
        sleep(3)
        picture("sideways")
        // Away and back.
        XCUIDevice.shared.press(.home)
        sleep(3)
        app.activate()
        sleep(3)
        picture("back")
        app.buttons["Menu"].tap()
        app.buttons["Disconnect"].tap()
        XCTAssert(app.staticTexts["Film"].waitForExistence(timeout: 5))
        sleep(1)
    }
}
