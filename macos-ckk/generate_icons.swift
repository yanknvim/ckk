import AppKit
import Foundation

guard CommandLine.arguments.count == 2 || CommandLine.arguments.count == 3 else {
    fputs("Usage: generate_icons.swift <output-resources-dir> [app-icon.svg]\n", stderr)
    exit(1)
}

let outDir = URL(fileURLWithPath: CommandLine.arguments[1], isDirectory: true)
try FileManager.default.createDirectory(at: outDir, withIntermediateDirectories: true)

let icons: [(filename: String, glyph: String, fontSize: CGFloat)] = [
    ("ckk-hiragana.tiff", "あ", 11.5),
    ("ckk-katakana.tiff", "ア", 11.5),
    ("ckk-halfwidth-katakana.tiff", "ｱ", 12.0),
    ("ckk-fullwidth-latin.tiff", "Ａ", 11.5),
    ("ckk-latin.tiff", "A", 12.0),
]

func renderBitmap(glyph: String, fontSize: CGFloat, pixelSize: Int) -> NSBitmapImageRep {
    let rep = NSBitmapImageRep(
        bitmapDataPlanes: nil,
        pixelsWide: pixelSize,
        pixelsHigh: pixelSize,
        bitsPerSample: 8,
        samplesPerPixel: 4,
        hasAlpha: true,
        isPlanar: false,
        colorSpaceName: .calibratedRGB,
        bytesPerRow: 0,
        bitsPerPixel: 0
    )!
    rep.size = NSSize(width: 16, height: 16)

    NSGraphicsContext.saveGraphicsState()
    let ctx = NSGraphicsContext(bitmapImageRep: rep)!
    NSGraphicsContext.current = ctx
    ctx.shouldAntialias = true

    // Rounded border template icon matching native macOS Japanese input source badges.
    let boxRect = NSRect(x: 1.0, y: 1.0, width: 14.0, height: 14.0)
    let path = NSBezierPath(roundedRect: boxRect, xRadius: 3.0, yRadius: 3.0)
    path.lineWidth = 1.2
    NSColor.black.setStroke()
    path.stroke()

    let font = NSFont.systemFont(ofSize: fontSize, weight: .semibold)
    let attrs: [NSAttributedString.Key: Any] = [
        .font: font,
        .foregroundColor: NSColor.black,
    ]
    let str = NSAttributedString(string: glyph, attributes: attrs)
    let textSize = str.size()
    let drawPoint = NSPoint(
        x: (16.0 - textSize.width) / 2.0,
        y: (16.0 - textSize.height) / 2.0 - 0.3
    )
    str.draw(at: drawPoint)

    NSGraphicsContext.restoreGraphicsState()
    return rep
}

for item in icons {
    let rep1x = renderBitmap(glyph: item.glyph, fontSize: item.fontSize, pixelSize: 16)
    let rep2x = renderBitmap(glyph: item.glyph, fontSize: item.fontSize, pixelSize: 32)
    guard let data = NSBitmapImageRep.tiffRepresentationOfImageReps(in: [rep1x, rep2x]) else {
        fputs("Failed to generate TIFF for \(item.filename)\n", stderr)
        exit(1)
    }
    try data.write(to: outDir.appendingPathComponent(item.filename))
}

func generateAppIcon(svgURL: URL, outDir: URL) throws {
    guard let svgImage = NSImage(contentsOf: svgURL) else {
        fputs("Failed to load SVG app icon from \(svgURL.path)\n", stderr)
        exit(1)
    }

    let iconsetDir = outDir.appendingPathComponent("CKK.iconset", isDirectory: true)
    let fm = FileManager.default
    try? fm.removeItem(at: iconsetDir)
    try fm.createDirectory(at: iconsetDir, withIntermediateDirectories: true)
    defer { try? fm.removeItem(at: iconsetDir) }

    let entries: [(name: String, pixels: Int)] = [
        ("icon_16x16.png", 16),
        ("icon_16x16@2x.png", 32),
        ("icon_32x32.png", 32),
        ("icon_32x32@2x.png", 64),
        ("icon_128x128.png", 128),
        ("icon_128x128@2x.png", 256),
        ("icon_256x256.png", 256),
        ("icon_256x256@2x.png", 512),
        ("icon_512x512.png", 512),
        ("icon_512x512@2x.png", 1024),
    ]

    for entry in entries {
        let rep = NSBitmapImageRep(
            bitmapDataPlanes: nil,
            pixelsWide: entry.pixels,
            pixelsHigh: entry.pixels,
            bitsPerSample: 8,
            samplesPerPixel: 4,
            hasAlpha: true,
            isPlanar: false,
            colorSpaceName: .deviceRGB,
            bytesPerRow: 0,
            bitsPerPixel: 0
        )!
        rep.size = NSSize(width: entry.pixels, height: entry.pixels)

        NSGraphicsContext.saveGraphicsState()
        let ctx = NSGraphicsContext(bitmapImageRep: rep)!
        NSGraphicsContext.current = ctx
        ctx.imageInterpolation = .high
        svgImage.draw(in: NSRect(x: 0, y: 0, width: entry.pixels, height: entry.pixels))
        NSGraphicsContext.restoreGraphicsState()

        guard let png = rep.representation(using: .png, properties: [:]) else {
            fputs("Failed to render \(entry.name)\n", stderr)
            exit(1)
        }
        try png.write(to: iconsetDir.appendingPathComponent(entry.name))
    }

    let icnsURL = outDir.appendingPathComponent("CKK.icns")
    let proc = Process()
    proc.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
    proc.arguments = ["-c", "icns", iconsetDir.path, "-o", icnsURL.path]
    try proc.run()
    proc.waitUntilExit()
    if proc.terminationStatus != 0 {
        fputs("iconutil failed with status \(proc.terminationStatus)\n", stderr)
        exit(1)
    }
}

if CommandLine.arguments.count == 3 {
    let svgURL = URL(fileURLWithPath: CommandLine.arguments[2])
    try generateAppIcon(svgURL: svgURL, outDir: outDir)
}
