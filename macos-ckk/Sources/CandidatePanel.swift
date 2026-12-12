import AppKit

/// Native floating NSPanel displaying CKK live preview (Stage 1) and conversion candidates (Stage 2).
/// Using a custom non-activating NSPanel avoids macOS IMKCandidates positioning glitches and supports
/// live-preview headers, annotations, paging, and direct mouse click selection.
final class CandidatePanel {
    static let shared = CandidatePanel()

    private let panel: NSPanel
    private let effectView: NSVisualEffectView
    private let stackView: NSStackView
    private let pageSize = 9

    private var onSelect: ((Int) -> Void)?

    private init() {
        panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 220, height: 40),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        panel.level = NSWindow.Level(rawValue: Int(CGWindowLevelForKey(.popUpMenuWindow)))
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        panel.isFloatingPanel = true
        panel.hidesOnDeactivate = false
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = true
        panel.ignoresMouseEvents = false

        effectView = NSVisualEffectView()
        effectView.material = .popover
        effectView.blendingMode = .behindWindow
        effectView.state = .active
        effectView.wantsLayer = true
        effectView.layer?.cornerRadius = 8
        effectView.layer?.masksToBounds = true
        effectView.layer?.borderWidth = 0.5
        effectView.layer?.borderColor = NSColor.separatorColor.cgColor

        stackView = NSStackView()
        stackView.orientation = .vertical
        stackView.alignment = .leading
        stackView.spacing = 2
        stackView.edgeInsets = NSEdgeInsets(top: 6, left: 6, bottom: 6, right: 6)
        stackView.translatesAutoresizingMaskIntoConstraints = false

        effectView.addSubview(stackView)
        NSLayoutConstraint.activate([
            stackView.topAnchor.constraint(equalTo: effectView.topAnchor),
            stackView.bottomAnchor.constraint(equalTo: effectView.bottomAnchor),
            stackView.leadingAnchor.constraint(equalTo: effectView.leadingAnchor),
            stackView.trailingAnchor.constraint(equalTo: effectView.trailingAnchor),
        ])

        panel.contentView = effectView
    }

    func hide() {
        onSelect = nil
        if panel.isVisible {
            panel.orderOut(nil)
        }
    }

    func update(
        view: CkkCandidateView,
        caretRect: NSRect,
        onSelect: @escaping (Int) -> Void
    ) {
        guard !view.items.isEmpty else {
            hide()
            return
        }

        self.onSelect = onSelect
        for sub in stackView.arrangedSubviews {
            stackView.removeArrangedSubview(sub)
            sub.removeFromSuperview()
        }

        let total = view.items.count
        let clampedSelected = max(0, min(view.selected, total - 1))
        let pageIndex = clampedSelected / pageSize
        let startIdx = pageIndex * pageSize
        let endIdx = min(startIdx + pageSize, total)
        let totalPages = (total + pageSize - 1) / pageSize

        // Subtle header for Stage-1 live preview or multi-page indicator.
        if view.isPreview {
            let header = makeHeaderLabel("プレビュー · Tab確定 / Space展開")
            stackView.addArrangedSubview(header)
        } else if totalPages > 1 {
            let header = makeHeaderLabel("変換候補  \(pageIndex + 1)/\(totalPages)")
            stackView.addArrangedSubview(header)
        }

        var maxWidth: CGFloat = view.isPreview ? 210 : 180
        var rows: [CandidateRowView] = []

        for idx in startIdx..<endIdx {
            let item = view.items[idx]
            let displayNum = idx - startIdx + 1
            let isSelected = (idx == clampedSelected) && !view.isPreview
            let row = CandidateRowView(
                index: idx,
                numberText: view.isPreview ? "▸" : "\(displayNum)",
                surface: item.surface,
                annotation: item.annotation,
                source: item.source,
                isSelected: isSelected,
                isPreview: view.isPreview
            ) { [weak self] clickedIdx in
                self?.onSelect?(clickedIdx)
            }
            maxWidth = max(maxWidth, row.fittingSize.width + 16)
            rows.append(row)
        }

        let clampedWidth = min(max(maxWidth, 160), 480)
        for row in rows {
            row.widthAnchor.constraint(equalToConstant: clampedWidth).isActive = true
            stackView.addArrangedSubview(row)
        }

        effectView.layoutSubtreeIfNeeded()
        let contentSize = stackView.fittingSize
        let finalSize = NSSize(
            width: max(clampedWidth + 12, contentSize.width),
            height: contentSize.height
        )

        let origin = computeOrigin(panelSize: finalSize, caretRect: caretRect)
        panel.setFrame(NSRect(origin: origin, size: finalSize), display: true)
        if !panel.isVisible {
            panel.orderFront(nil)
        }
    }

    private func makeHeaderLabel(_ text: String) -> NSTextField {
        let label = NSTextField(labelWithString: text)
        label.font = NSFont.systemFont(ofSize: 10.5, weight: .medium)
        label.textColor = NSColor.secondaryLabelColor
        label.lineBreakMode = .byTruncatingTail
        return label
    }

    private func computeOrigin(panelSize: NSSize, caretRect: NSRect) -> NSPoint {
        let screen = NSScreen.screens.first(where: { $0.frame.contains(caretRect.origin) })
            ?? NSScreen.main
        let visible = screen?.visibleFrame ?? NSRect(x: 0, y: 0, width: 1440, height: 900)

        let gap: CGFloat = 4
        var x = caretRect.minX
        var y = caretRect.minY - panelSize.height - gap

        // If the panel would clip below the screen, flip it above the line.
        if y < visible.minY {
            y = caretRect.maxY + gap
        }
        // Clamp within horizontal & vertical visible bounds.
        if x + panelSize.width > visible.maxX - 4 {
            x = visible.maxX - panelSize.width - 4
        }
        if x < visible.minX + 4 {
            x = visible.minX + 4
        }
        if y + panelSize.height > visible.maxY - 4 {
            y = visible.maxY - panelSize.height - 4
        }
        if y < visible.minY + 4 {
            y = visible.minY + 4
        }

        return NSPoint(x: x, y: y)
    }
}

private final class CandidateRowView: NSView {
    private let index: Int
    private let onClick: (Int) -> Void

    init(
        index: Int,
        numberText: String,
        surface: String,
        annotation: String?,
        source: String?,
        isSelected: Bool,
        isPreview: Bool,
        onClick: @escaping (Int) -> Void
    ) {
        self.index = index
        self.onClick = onClick
        super.init(frame: .zero)

        wantsLayer = true
        layer?.cornerRadius = 5
        if isSelected {
            layer?.backgroundColor = NSColor.controlAccentColor.cgColor
        } else if isPreview {
            layer?.backgroundColor = NSColor.quaternaryLabelColor.cgColor
        }

        let numLabel = NSTextField(labelWithString: numberText)
        numLabel.font = NSFont.monospacedDigitSystemFont(ofSize: 11.5, weight: .medium)
        numLabel.textColor = isSelected ? NSColor.white.withAlphaComponent(0.85) : NSColor.tertiaryLabelColor
        numLabel.setContentHuggingPriority(.required, for: .horizontal)

        let surfaceLabel = NSTextField(labelWithString: surface)
        surfaceLabel.font = NSFont.systemFont(ofSize: 14, weight: isSelected ? .semibold : .regular)
        surfaceLabel.textColor = isSelected ? NSColor.white : NSColor.labelColor
        surfaceLabel.lineBreakMode = .byTruncatingTail

        let hStack = NSStackView(views: [numLabel, surfaceLabel])
        hStack.orientation = .horizontal
        hStack.alignment = .firstBaseline
        hStack.spacing = 6
        hStack.edgeInsets = NSEdgeInsets(top: 3, left: 6, bottom: 3, right: 6)
        hStack.translatesAutoresizingMaskIntoConstraints = false

        if let ann = annotation, !ann.isEmpty {
            let annLabel = NSTextField(labelWithString: ann)
            annLabel.font = NSFont.systemFont(ofSize: 11)
            annLabel.textColor = isSelected ? NSColor.white.withAlphaComponent(0.8) : NSColor.secondaryLabelColor
            annLabel.lineBreakMode = .byTruncatingTail
            hStack.addArrangedSubview(annLabel)
        }

        if let badge = Self.sourceBadge(source) {
            let spacer = NSView()
            spacer.setContentHuggingPriority(.defaultLow, for: .horizontal)
            hStack.addArrangedSubview(spacer)

            let badgeLabel = NSTextField(labelWithString: badge)
            badgeLabel.font = NSFont.systemFont(ofSize: 10, weight: .medium)
            badgeLabel.textColor = isSelected ? NSColor.white.withAlphaComponent(0.75) : NSColor.tertiaryLabelColor
            badgeLabel.setContentHuggingPriority(.required, for: .horizontal)
            hStack.addArrangedSubview(badgeLabel)
        }

        addSubview(hStack)
        NSLayoutConstraint.activate([
            hStack.topAnchor.constraint(equalTo: topAnchor),
            hStack.bottomAnchor.constraint(equalTo: bottomAnchor),
            hStack.leadingAnchor.constraint(equalTo: leadingAnchor),
            hStack.trailingAnchor.constraint(equalTo: trailingAnchor),
        ])
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) is not supported")
    }

    override func mouseDown(with event: NSEvent) {
        onClick(index)
    }

    private static func sourceBadge(_ source: String?) -> String? {
        switch source {
        case "User": return "辞書"
        case "Learned": return "学習"
        case "ExternalSkk": return "SKK"
        case "Zenz": return "AI"
        default: return nil
        }
    }
}
