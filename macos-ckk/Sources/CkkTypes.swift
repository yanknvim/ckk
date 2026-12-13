import Foundation
import Carbon.HIToolbox

/// Mirrors `ckk_core::engine::InputMode` serialized as JSON strings by `ckkd`.
enum CkkInputMode: String, Codable, CaseIterable {
    case hiragana = "Hiragana"
    case katakana = "Katakana"
    case halfWidthKatakana = "HalfWidthKatakana"
    case fullWidthLatin = "FullWidthLatin"
    case latin = "Latin"

    var inputModeID: String {
        switch self {
        case .hiragana:
            return "net.uneu.inputmethod.CKK.hiragana"
        case .katakana:
            return "net.uneu.inputmethod.CKK.katakana"
        case .halfWidthKatakana:
            return "net.uneu.inputmethod.CKK.halfwidth_katakana"
        case .fullWidthLatin:
            return "net.uneu.inputmethod.CKK.fullwidth_latin"
        case .latin:
            return "net.uneu.inputmethod.CKK.latin"
        }
    }

    var shortLabel: String {
        switch self {
        case .hiragana: return "あ"
        case .katakana: return "ア"
        case .halfWidthKatakana: return "ｱ"
        case .fullWidthLatin: return "Ａ"
        case .latin: return "A"
        }
    }

    var displayName: String {
        switch self {
        case .hiragana: return "ひらがな (あ)"
        case .katakana: return "カタカナ (ア)"
        case .halfWidthKatakana: return "半角カタカナ (ｱ)"
        case .fullWidthLatin: return "全角英数 (Ａ)"
        case .latin: return "英数 (A)"
        }
    }

    static func from(inputModeID: String) -> CkkInputMode? {
        switch inputModeID {
        case "net.uneu.inputmethod.CKK.hiragana":
            return .hiragana
        case "net.uneu.inputmethod.CKK.katakana":
            return .katakana
        case "net.uneu.inputmethod.CKK.halfwidth_katakana":
            return .halfWidthKatakana
        case "net.uneu.inputmethod.CKK.fullwidth_latin":
            return .fullWidthLatin
        case "net.uneu.inputmethod.CKK.latin":
            return .latin
        default:
            return nil
        }
    }
}

/// Mirrors `ckk_core::engine::Key` serde representation.
enum CkkKey: Equatable {
    case char(String)
    case space
    case enter
    case tab
    case backspace
    case escape
    case up
    case down
    case left
    case right
    case other(String)

    func toJSONObject() -> Any {
        switch self {
        case .char(let s):
            return ["Char": s]
        case .space:
            return "Space"
        case .enter:
            return "Enter"
        case .tab:
            return "Tab"
        case .backspace:
            return "Backspace"
        case .escape:
            return "Escape"
        case .up:
            return "Up"
        case .down:
            return "Down"
        case .left:
            return "Left"
        case .right:
            return "Right"
        case .other(let s):
            return ["Other": s]
        }
    }
}

struct CkkKeyEvent: Equatable {
    let key: CkkKey
    let shift: Bool
    let ctrl: Bool
    let alt: Bool
}

enum TranslatedKeyAction: Equatable {
    case passThrough
    case setMode(CkkInputMode)
    case key(CkkKeyEvent)
}

/// Pure translation from macOS virtual keyCode + modifier flags + characters to CKK key events.
/// Kept decoupled from NSEvent so it can be unit-tested directly without AppKit UI events.
enum CkkKeyTranslator {
    static func translate(
        keyCode: UInt16,
        characters: String?,
        charactersIgnoringModifiers: String?,
        shift: Bool,
        ctrl: Bool,
        option: Bool,
        command: Bool
    ) -> TranslatedKeyAction {
        // Always pass Command and Option shortcuts through untouched.
        if command || option {
            return .passThrough
        }

        // JIS keyboard Eisu / Kana hardware keys.
        if Int(keyCode) == kVK_JIS_Eisu {
            return .setMode(.latin)
        }
        if Int(keyCode) == kVK_JIS_Kana {
            return .setMode(.hiragana)
        }

        // Special non-character keys checked by hardware keyCode first so Ctrl-j / Ctrl-m / Ctrl-h
        // are never misclassified as Enter or Backspace.
        switch Int(keyCode) {
        case kVK_Return, kVK_ANSI_KeypadEnter:
            return .key(CkkKeyEvent(key: .enter, shift: shift, ctrl: ctrl, alt: false))
        case kVK_Tab:
            return .key(CkkKeyEvent(key: .tab, shift: shift, ctrl: ctrl, alt: false))
        case kVK_Space:
            return .key(CkkKeyEvent(key: .space, shift: shift, ctrl: ctrl, alt: false))
        case kVK_Delete:
            return .key(CkkKeyEvent(key: .backspace, shift: shift, ctrl: ctrl, alt: false))
        case kVK_Escape:
            return .key(CkkKeyEvent(key: .escape, shift: shift, ctrl: ctrl, alt: false))
        case kVK_LeftArrow:
            return .key(CkkKeyEvent(key: .left, shift: shift, ctrl: ctrl, alt: false))
        case kVK_RightArrow:
            return .key(CkkKeyEvent(key: .right, shift: shift, ctrl: ctrl, alt: false))
        case kVK_DownArrow:
            return .key(CkkKeyEvent(key: .down, shift: shift, ctrl: ctrl, alt: false))
        case kVK_UpArrow:
            return .key(CkkKeyEvent(key: .up, shift: shift, ctrl: ctrl, alt: false))
        default:
            break
        }

        // When Ctrl is held, AppKit puts control codes (0x01..0x1A) into `characters`,
        // so read the printable base character from `charactersIgnoringModifiers`.
        let source = ctrl ? (charactersIgnoringModifiers ?? characters) : characters
        if let source = source, source.unicodeScalars.count == 1, let scalar = source.unicodeScalars.first {
            let v = scalar.value
            if v == 0x20 {
                return .key(CkkKeyEvent(key: .space, shift: shift, ctrl: ctrl, alt: false))
            }
            if v >= 0x21 && v <= 0x7E {
                return .key(CkkKeyEvent(key: .char(String(scalar)), shift: shift, ctrl: ctrl, alt: false))
            }
        }

        return .key(CkkKeyEvent(key: .other("keycode-\(keyCode)"), shift: shift, ctrl: ctrl, alt: false))
    }
}

struct CkkCandidate: Decodable, Equatable {
    let surface: String
    let annotation: String?
    let source: String?
}

struct CkkPreeditView: Decodable, Equatable {
    let text: String
    let cursorBytes: Int

    enum CodingKeys: String, CodingKey {
        case text
        case cursorBytes = "cursor_bytes"
    }
}

struct CkkCandidateView: Decodable, Equatable {
    let items: [CkkCandidate]
    let selected: Int
    let isPreview: Bool

    enum CodingKeys: String, CodingKey {
        case items
        case selected
        case isPreview = "is_preview"
    }
}

struct CkkEngineOutput: Decodable, Equatable {
    let consumed: Bool
    let commit: String?
    let preedit: CkkPreeditView
    let candidates: CkkCandidateView
    let previewNeeded: Bool
    let mode: CkkInputMode

    enum CodingKeys: String, CodingKey {
        case consumed
        case commit
        case preedit
        case candidates
        case previewNeeded = "preview_needed"
        case mode
    }
}

struct CkkDaemonResponse: Decodable {
    let ok: Bool
    let error: String?
    let zenzAvailable: Bool?
    let previewDebounceMs: UInt64?
    let output: CkkEngineOutput?

    enum CodingKeys: String, CodingKey {
        case ok
        case error
        case zenzAvailable = "zenz_available"
        case previewDebounceMs = "preview_debounce_ms"
        case output
    }
}

/// Converts a UTF-8 byte offset (from Rust `ckk-core`) into a UTF-16 code unit offset (for `IMKTextInput`).
func utf16Offset(in text: String, utf8ByteOffset: Int) -> Int {
    if utf8ByteOffset <= 0 {
        return 0
    }
    let totalUtf8 = text.utf8.count
    if utf8ByteOffset >= totalUtf8 {
        return text.utf16.count
    }

    var utf8Seen = 0
    var utf16Seen = 0
    for scalar in text.unicodeScalars {
        let step = scalar.utf8.count
        if utf8Seen + step > utf8ByteOffset {
            break
        }
        utf8Seen += step
        utf16Seen += scalar.utf16.count
    }
    return utf16Seen
}
