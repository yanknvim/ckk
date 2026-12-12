import AppKit
import Carbon.HIToolbox
import InputMethodKit

/// Native macOS `IMKInputController` bridging InputMethodKit to the `ckkd` daemon.
@objc(CKKInputController)
final class CKKInputController: IMKInputController {
    private static var nextSessionNumber: UInt64 = 1

    private let sessionId: String
    private var currentMode: CkkInputMode = .hiragana
    private var hasMarkedText: Bool = false
    private var isComposing: Bool = false
    private var isSyncingMode: Bool = false
    private var previewWorkItem: DispatchWorkItem?
    private var previewGeneration: UInt64 = 0

    override init!(server: IMKServer!, delegate: Any!, client inputClient: Any!) {
        let num = Self.nextSessionNumber
        Self.nextSessionNumber += 1
        self.sessionId = "mac-\(num)"
        super.init(server: server, delegate: delegate, client: inputClient)
    }

    deinit {
        cancelPreview()
        let sid = sessionId
        DispatchQueue.global(qos: .utility).async {
            _ = CkkClient.shared.request([
                "op": "drop_session",
                "session": sid,
            ])
        }
    }

    // MARK: - Lifecycle

    override func activateServer(_ sender: Any!) {
        super.activateServer(sender)
        syncModeToSystem(client: sender as? IMKTextInput)
    }

    override func deactivateServer(_ sender: Any!) {
        cancelPreview()
        CandidatePanel.shared.hide()
        if let client = sender as? IMKTextInput, hasMarkedText {
            commitComposition(client)
        } else {
            _ = CkkClient.shared.request([
                "op": "reset",
                "session": sessionId,
            ])
        }
        hasMarkedText = false
        isComposing = false
        super.deactivateServer(sender)
    }

    override func commitComposition(_ sender: Any!) {
        cancelPreview()
        CandidatePanel.shared.hide()
        guard let client = (sender as? IMKTextInput) ?? self.client() else {
            _ = CkkClient.shared.request(["op": "reset", "session": sessionId])
            hasMarkedText = false
            isComposing = false
            return
        }

        if hasMarkedText || isComposing {
            if let resp = CkkClient.shared.request(["op": "commit", "session": sessionId]),
               resp.ok,
               let output = resp.output {
                apply(output: output, to: client)
                return
            }
            clearMarkedText(client)
        } else {
            _ = CkkClient.shared.request(["op": "reset", "session": sessionId])
        }
    }

    override func setValue(_ value: Any!, forTag tag: Int, client sender: Any!) {
        if tag == kTextServiceInputModePropertyTag,
           !isSyncingMode,
           let modeID = value as? String,
           let targetMode = CkkInputMode.from(inputModeID: modeID),
           targetMode != currentMode {
            switchMode(targetMode, client: (sender as? IMKTextInput) ?? self.client())
        }
        super.setValue(value, forTag: tag, client: sender)
    }

    // MARK: - Key Event Handling

    override func handle(_ event: NSEvent!, client sender: Any!) -> Bool {
        guard let event = event, event.type == .keyDown else {
            return false
        }
        guard let client = (sender as? IMKTextInput) ?? self.client() else {
            return false
        }

        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        let action = CkkKeyTranslator.translate(
            keyCode: event.keyCode,
            characters: event.characters,
            charactersIgnoringModifiers: event.charactersIgnoringModifiers,
            shift: flags.contains(.shift),
            ctrl: flags.contains(.control),
            option: flags.contains(.option),
            command: flags.contains(.command)
        )

        switch action {
        case .passThrough:
            return false

        case .setMode(let mode):
            cancelPreview()
            switchMode(mode, client: client)
            return true

        case .key(let keyEvent):
            cancelPreview()

            var req: [String: Any] = [
                "op": "key",
                "session": sessionId,
                "key": keyEvent.key.toJSONObject(),
                "shift": keyEvent.shift,
                "ctrl": keyEvent.ctrl,
                "alt": keyEvent.alt,
            ]

            // Only query surrounding text when composing (▽ / ▼ / inline English)
            // so direct hiragana/latin typing has zero IPC overhead with the host app.
            if isComposing {
                let (left, right) = extractSurrounding(from: client)
                if let left = left { req["left"] = left }
                if let right = right { req["right"] = right }
            }

            guard let resp = CkkClient.shared.request(req),
                  resp.ok,
                  let output = resp.output else {
                // Safe fallback: daemon unavailable -> pass key through untouched.
                return false
            }

            apply(output: output, to: client)
            return output.consumed
        }
    }

    // MARK: - Menu Bar

    override func menu() -> NSMenu! {
        let menu = NSMenu(title: "CKK")

        let statusText: String
        if CkkClient.shared.isConnected {
            statusText = CkkClient.shared.zenzAvailable
                ? "CKK · Zenz オンライン"
                : "CKK · 辞書フォールバック"
        } else {
            statusText = "CKK · デーモン未接続"
        }
        let statusItem = NSMenuItem(title: statusText, action: nil, keyEquivalent: "")
        statusItem.isEnabled = false
        menu.addItem(statusItem)
        menu.addItem(NSMenuItem.separator())

        for mode in CkkInputMode.allCases {
            let item = NSMenuItem(
                title: mode.displayName,
                action: #selector(selectModeFromMenu(_:)),
                keyEquivalent: ""
            )
            item.target = self
            item.representedObject = mode.rawValue
            item.state = (mode == currentMode) ? .on : .off
            menu.addItem(item)
        }

        menu.addItem(NSMenuItem.separator())

        let configItem = NSMenuItem(
            title: "設定ファイルを開く...",
            action: #selector(openConfigFile(_:)),
            keyEquivalent: ""
        )
        configItem.target = self
        menu.addItem(configItem)

        let dictItem = NSMenuItem(
            title: "ユーザー辞書を開く...",
            action: #selector(openUserDictFile(_:)),
            keyEquivalent: ""
        )
        dictItem.target = self
        menu.addItem(dictItem)

        let restartItem = NSMenuItem(
            title: "ckkd を再起動",
            action: #selector(restartDaemonAction(_:)),
            keyEquivalent: ""
        )
        restartItem.target = self
        menu.addItem(restartItem)

        return menu
    }

    @objc private func selectModeFromMenu(_ sender: NSMenuItem) {
        guard let raw = sender.representedObject as? String,
              let mode = CkkInputMode(rawValue: raw) else {
            return
        }
        switchMode(mode, client: self.client())
    }

    @objc private func openConfigFile(_ sender: Any?) {
        let path = "\(NSHomeDirectory())/.config/ckk/config.toml"
        let dir = (path as NSString).deletingLastPathComponent
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        if !FileManager.default.fileExists(atPath: path) {
            FileManager.default.createFile(
                atPath: path,
                contents: "# CKK configuration\nsticky_shift_key = \";\"\n".data(using: .utf8)
            )
        }
        NSWorkspace.shared.open(URL(fileURLWithPath: path))
    }

    @objc private func openUserDictFile(_ sender: Any?) {
        let path = "\(NSHomeDirectory())/.local/share/ckk/user.jisyo"
        let dir = (path as NSString).deletingLastPathComponent
        try? FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        if !FileManager.default.fileExists(atPath: path) {
            FileManager.default.createFile(atPath: path, contents: Data())
        }
        NSWorkspace.shared.open(URL(fileURLWithPath: path))
    }

    @objc private func restartDaemonAction(_ sender: Any?) {
        cancelPreview()
        CandidatePanel.shared.hide()
        CkkClient.shared.restartDaemon()
    }

    // MARK: - Helpers

    private func switchMode(_ mode: CkkInputMode, client: IMKTextInput?) {
        cancelPreview()
        if let resp = CkkClient.shared.request([
            "op": "set_mode",
            "session": sessionId,
            "mode": mode.rawValue,
        ]), resp.ok, let output = resp.output {
            if let client = client {
                apply(output: output, to: client)
            } else {
                currentMode = output.mode
            }
        } else {
            currentMode = mode
            syncModeToSystem(client: client)
        }
    }

    private func syncModeToSystem(client: IMKTextInput?) {
        guard let client = client else { return }
        isSyncingMode = true
        client.selectMode(currentMode.inputModeID)
        isSyncingMode = false
    }

    private func apply(output: CkkEngineOutput, to client: IMKTextInput) {
        if output.mode != currentMode {
            currentMode = output.mode
            syncModeToSystem(client: client)
        }

        if let commit = output.commit, !commit.isEmpty {
            client.insertText(
                commit,
                replacementRange: NSRange(location: NSNotFound, length: NSNotFound)
            )
            hasMarkedText = false
        }

        let preeditText = output.preedit.text
        if !preeditText.isEmpty {
            let utf16Len = preeditText.utf16.count
            let cursorUtf16 = utf16Offset(in: preeditText, utf8ByteOffset: output.preedit.cursorBytes)
            let style = preeditText.hasPrefix("▼")
                ? Int(kTSMHiliteSelectedConvertedText)
                : Int(kTSMHiliteSelectedRawText)
            let attrs = self.mark(
                forStyle: style,
                at: NSRange(location: 0, length: utf16Len)
            ) as? [NSAttributedString.Key: Any] ?? [
                .underlineStyle: NSUnderlineStyle.single.rawValue,
            ]
            let attrStr = NSAttributedString(string: preeditText, attributes: attrs)
            client.setMarkedText(
                attrStr,
                selectionRange: NSRange(location: cursorUtf16, length: 0),
                replacementRange: NSRange(location: NSNotFound, length: NSNotFound)
            )
            hasMarkedText = true
            isComposing = true
        } else {
            if hasMarkedText {
                clearMarkedText(client)
            }
            isComposing = false
        }

        if !output.candidates.items.isEmpty {
            let rect = caretRect(for: client)
            CandidatePanel.shared.update(view: output.candidates, caretRect: rect) { [weak self] idx in
                self?.selectCandidate(index: idx, client: client)
            }
        } else {
            CandidatePanel.shared.hide()
        }

        if output.previewNeeded {
            schedulePreview(for: client)
        }
    }

    private func clearMarkedText(_ client: IMKTextInput) {
        client.setMarkedText(
            "",
            selectionRange: NSRange(location: 0, length: 0),
            replacementRange: NSRange(location: NSNotFound, length: NSNotFound)
        )
        hasMarkedText = false
    }

    private func schedulePreview(for client: IMKTextInput) {
        cancelPreview()
        previewGeneration &+= 1
        let gen = previewGeneration
        let delayMs = CkkClient.shared.previewDebounceMs

        let work = DispatchWorkItem { [weak self] in
            guard let self = self, self.previewGeneration == gen else { return }
            self.triggerPreview(generation: gen, client: client)
        }
        previewWorkItem = work
        DispatchQueue.main.asyncAfter(
            deadline: .now() + .milliseconds(Int(delayMs)),
            execute: work
        )
    }

    private func cancelPreview() {
        previewGeneration &+= 1
        previewWorkItem?.cancel()
        previewWorkItem = nil
    }

    private func triggerPreview(generation: UInt64, client: IMKTextInput) {
        let (left, right) = extractSurrounding(from: client)
        var req: [String: Any] = [
            "op": "preview",
            "session": sessionId,
        ]
        if let left = left { req["left"] = left }
        if let right = right { req["right"] = right }

        DispatchQueue.global(qos: .userInteractive).async { [weak self] in
            guard let resp = CkkClient.shared.request(req),
                  resp.ok,
                  let output = resp.output else {
                return
            }
            DispatchQueue.main.async {
                guard let self = self, self.previewGeneration == generation else { return }
                self.apply(output: output, to: client)
            }
        }
    }

    private func selectCandidate(index: Int, client: IMKTextInput) {
        cancelPreview()
        guard let resp = CkkClient.shared.request([
            "op": "select",
            "session": sessionId,
            "index": index,
        ]), resp.ok, let output = resp.output else {
            return
        }
        apply(output: output, to: client)
    }

    private func extractSurrounding(from client: IMKTextInput) -> (String?, String?) {
        let sel = client.selectedRange()
        guard sel.location != NSNotFound else {
            return (nil, nil)
        }

        let marked = client.markedRange()
        let anchorStart: Int
        let anchorEnd: Int
        if marked.location != NSNotFound && marked.length > 0 {
            anchorStart = marked.location
            anchorEnd = marked.location + marked.length
        } else {
            anchorStart = sel.location
            anchorEnd = sel.location + sel.length
        }

        let docLen = client.length()
        if docLen != NSNotFound && docLen > 0 && anchorStart > docLen {
            return (nil, nil)
        }

        var leftText: String? = nil
        if anchorStart > 0 {
            let leftLen = min(anchorStart, 64)
            let range = NSRange(location: anchorStart - leftLen, length: leftLen)
            if let attr = client.attributedSubstring(from: range) {
                leftText = attr.string
            } else {
                // Host app does not support attributedSubstring; let ckk-core use its ring buffer.
                return (nil, nil)
            }
        }

        var rightText: String? = nil
        if docLen != NSNotFound && docLen > anchorEnd {
            let rightLen = min(docLen - anchorEnd, 32)
            if rightLen > 0,
               let attr = client.attributedSubstring(from: NSRange(location: anchorEnd, length: rightLen)) {
                rightText = attr.string
            }
        }

        // At document start (anchorStart == 0), pass left="" only when right context is available.
        if leftText == nil && anchorStart == 0 && rightText != nil {
            leftText = ""
        }

        return (leftText, rightText)
    }

    private func caretRect(for client: IMKTextInput) -> NSRect {
        var rect = NSRect.zero
        let sel = client.selectedRange()
        let index = sel.location != NSNotFound ? sel.location : 0
        _ = client.attributes(forCharacterIndex: index, lineHeightRectangle: &rect)

        if rect.size.height <= 0 && rect.origin == .zero {
            // Fallback to mouse location if client does not report caret geometry.
            let mouse = NSEvent.mouseLocation
            rect = NSRect(x: mouse.x, y: mouse.y - 20, width: 1, height: 18)
        }
        return rect
    }
}
