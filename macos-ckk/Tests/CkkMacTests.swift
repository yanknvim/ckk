import Carbon.HIToolbox
import Foundation

@main
struct CkkMacTests {
    static var failures = 0

    static func expectEqual<T: Equatable>(_ actual: T, _ expected: T, _ message: String, line: Int = #line) {
        if actual != expected {
            fputs("FAIL (line \(line)): \(message)\n  actual:   \(actual)\n  expected: \(expected)\n", stderr)
            failures += 1
        }
    }

    static func expectTrue(_ cond: Bool, _ message: String, line: Int = #line) {
        if !cond {
            fputs("FAIL (line \(line)): \(message)\n", stderr)
            failures += 1
        }
    }

    static func main() {
        testKeyTranslation()
        testUtf16Offset()
        testLiveDaemonIntegration()

        if failures > 0 {
            fputs("FAILED: \(failures) test failure(s)\n", stderr)
            exit(1)
        }
        print("ALL MACOS SWIFT TESTS PASSED!")
    }

    static func testKeyTranslation() {
        // Command and Option shortcuts always pass through untouched.
        expectEqual(
            CkkKeyTranslator.translate(
                keyCode: UInt16(kVK_ANSI_C),
                characters: "c",
                charactersIgnoringModifiers: "c",
                shift: false, ctrl: false, option: false, command: true
            ),
            .passThrough,
            "Cmd-c should pass through"
        )
        expectEqual(
            CkkKeyTranslator.translate(
                keyCode: UInt16(kVK_ANSI_A),
                characters: "å",
                charactersIgnoringModifiers: "a",
                shift: false, ctrl: false, option: true, command: false
            ),
            .passThrough,
            "Opt-a should pass through"
        )

        // Ctrl-j must map to Char("j") with ctrl=true (NOT Enter, even though AppKit characters is "\n").
        expectEqual(
            CkkKeyTranslator.translate(
                keyCode: UInt16(kVK_ANSI_J),
                characters: "\n",
                charactersIgnoringModifiers: "j",
                shift: false, ctrl: true, option: false, command: false
            ),
            .key(CkkKeyEvent(key: .char("j"), shift: false, ctrl: true, alt: false)),
            "Ctrl-j should map to Char(j) ctrl=true"
        )

        // Ctrl-q maps to Char("q") with ctrl=true.
        expectEqual(
            CkkKeyTranslator.translate(
                keyCode: UInt16(kVK_ANSI_Q),
                characters: "\u{11}",
                charactersIgnoringModifiers: "q",
                shift: false, ctrl: true, option: false, command: false
            ),
            .key(CkkKeyEvent(key: .char("q"), shift: false, ctrl: true, alt: false)),
            "Ctrl-q should map to Char(q) ctrl=true"
        )

        // Sticky shift ';' without shift vs Shift+';' (':').
        expectEqual(
            CkkKeyTranslator.translate(
                keyCode: UInt16(kVK_ANSI_Semicolon),
                characters: ";",
                charactersIgnoringModifiers: ";",
                shift: false, ctrl: false, option: false, command: false
            ),
            .key(CkkKeyEvent(key: .char(";"), shift: false, ctrl: false, alt: false)),
            "Plain semicolon should map to Char(;)"
        )
        expectEqual(
            CkkKeyTranslator.translate(
                keyCode: UInt16(kVK_ANSI_Semicolon),
                characters: ":",
                charactersIgnoringModifiers: ";",
                shift: true, ctrl: false, option: false, command: false
            ),
            .key(CkkKeyEvent(key: .char(":"), shift: true, ctrl: false, alt: false)),
            "Shift+semicolon should preserve shifted ':' character"
        )

        // JIS hardware Eisu & Kana keys switch modes directly.
        expectEqual(
            CkkKeyTranslator.translate(
                keyCode: UInt16(kVK_JIS_Eisu),
                characters: "",
                charactersIgnoringModifiers: "",
                shift: false, ctrl: false, option: false, command: false
            ),
            .setMode(.latin),
            "JIS Eisu key should switch to Latin mode"
        )
        expectEqual(
            CkkKeyTranslator.translate(
                keyCode: UInt16(kVK_JIS_Kana),
                characters: "",
                charactersIgnoringModifiers: "",
                shift: false, ctrl: false, option: false, command: false
            ),
            .setMode(.hiragana),
            "JIS Kana key should switch to Hiragana mode"
        )

        // Return / Space / Backspace / Arrows
        expectEqual(
            CkkKeyTranslator.translate(
                keyCode: UInt16(kVK_Return),
                characters: "\r",
                charactersIgnoringModifiers: "\r",
                shift: false, ctrl: false, option: false, command: false
            ),
            .key(CkkKeyEvent(key: .enter, shift: false, ctrl: false, alt: false)),
            "Return maps to .enter"
        )
        expectEqual(
            CkkKeyTranslator.translate(
                keyCode: UInt16(kVK_Delete),
                characters: "\u{7F}",
                charactersIgnoringModifiers: "\u{7F}",
                shift: false, ctrl: false, option: false, command: false
            ),
            .key(CkkKeyEvent(key: .backspace, shift: false, ctrl: false, alt: false)),
            "Delete maps to .backspace"
        )
    }

    static func testUtf16Offset() {
        let text = "▽きょう" // ▽ (3B, 1 UTF-16) + き (3B) + ょ (3B) + う (3B) = 12 UTF-8 bytes, 4 UTF-16 units
        expectEqual(utf16Offset(in: text, utf8ByteOffset: 0), 0, "offset 0")
        expectEqual(utf16Offset(in: text, utf8ByteOffset: 3), 1, "after ▽")
        expectEqual(utf16Offset(in: text, utf8ByteOffset: 12), 4, "end of ▽きょう")
        expectEqual(utf16Offset(in: text, utf8ByteOffset: 99), 4, "clamped beyond end")

        // Surrogate pair (4 UTF-8 bytes, 2 UTF-16 code units)
        let emoji = "▼😀a"
        expectEqual(utf16Offset(in: emoji, utf8ByteOffset: 3), 1, "after ▼")
        expectEqual(utf16Offset(in: emoji, utf8ByteOffset: 7), 3, "after ▼😀")
        expectEqual(utf16Offset(in: emoji, utf8ByteOffset: 8), 4, "end of ▼😀a")
    }

    static func testLiveDaemonIntegration() {
        guard let ckkdPath = ProcessInfo.processInfo.environment["CKKD_TEST_BIN"], !ckkdPath.isEmpty else {
            return
        }

        let tmpDir = URL(fileURLWithPath: NSTemporaryDirectory())
            .appendingPathComponent("ckk-mac-test-\(getpid())", isDirectory: true)
        try? FileManager.default.removeItem(at: tmpDir)
        try! FileManager.default.createDirectory(at: tmpDir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: tmpDir) }

        let cfgPath = tmpDir.appendingPathComponent("config.toml")
        let userDict = tmpDir.appendingPathComponent("user.jisyo")
        let learning = tmpDir.appendingPathComponent("learning.json")
        let sockPath = tmpDir.appendingPathComponent("ckkd.sock")

        let cfgContent = """
        sticky_shift_key = ";"
        preview_debounce_ms = 20
        [zenz]
        model_path = "\(tmpDir.appendingPathComponent("missing.gguf").path)"
        [dictionary]
        user_dict_path = "\(userDict.path)"
        learning_path = "\(learning.path)"
        """
        try! cfgContent.write(to: cfgPath, atomically: true, encoding: .utf8)

        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: ckkdPath)
        proc.arguments = ["--config", cfgPath.path, "--socket", sockPath.path]
        proc.standardOutput = FileHandle.nullDevice
        proc.standardError = FileHandle.nullDevice
        try! proc.run()
        defer {
            proc.terminate()
            proc.waitUntilExit()
        }

        var ready = false
        for _ in 0..<40 {
            if FileManager.default.fileExists(atPath: sockPath.path) {
                ready = true
                break
            }
            Thread.sleep(forTimeInterval: 0.025)
        }
        expectTrue(ready, "ckkd should bind test Unix socket")

        let client = CkkClient(socketPath: sockPath.path, autoSpawn: false)
        let ping = client.ping()
        expectTrue(ping?.ok == true, "ping should succeed")
        expectEqual(ping?.previewDebounceMs, 20, "previewDebounceMs should come from config")

        let add = client.request(["op": "add_dict", "reading": "きょう", "surface": "今日"])
        expectTrue(add?.ok == true, "add_dict should succeed")

        let sid = "mac-test-1"
        for ch in [";", "k", "y", "o", "u"] {
            let r = client.request([
                "op": "key",
                "session": sid,
                "key": CkkKey.char(ch).toJSONObject(),
                "shift": false,
                "ctrl": false,
                "alt": false,
            ])
            expectTrue(r?.ok == true, "key \(ch) should succeed")
        }
        let conv = client.request([
            "op": "key",
            "session": sid,
            "key": CkkKey.space.toJSONObject(),
            "shift": false,
            "ctrl": false,
            "alt": false,
        ])
        expectEqual(conv?.output?.preedit.text, "▼今日", "Space should convert to ▼今日")

        let committed = client.request(["op": "commit", "session": sid])
        expectEqual(committed?.output?.commit, "今日", "commit op should flush ▼今日")

        let switched = client.request(["op": "set_mode", "session": sid, "mode": CkkInputMode.katakana.rawValue])
        expectEqual(switched?.output?.mode, .katakana, "set_mode should switch to Katakana")

        let kata = client.request([
            "op": "key",
            "session": sid,
            "key": CkkKey.char("a").toJSONObject(),
            "shift": false,
            "ctrl": false,
            "alt": false,
        ])
        expectEqual(kata?.output?.commit, "ア", "Katakana mode should commit ア")

        let drop = client.request(["op": "drop_session", "session": sid])
        expectTrue(drop?.ok == true, "drop_session should succeed")
    }
}
