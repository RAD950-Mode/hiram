// The app icon: the Ferrite icon (assets/logo/icon-1024.png) with the Bluetooth rune in the ring, drawn as the
// Ferrite Sim app's "S" is (light grey, round ends). Writes a 1024 x 1024 PNG.
//   swift make-icon.swift ICON-1024.png OUT.png

import AppKit

let args = CommandLine.arguments
guard args.count == 3, let base = NSImage(contentsOfFile: args[1]) else {
    FileHandle.standardError.write("usage: make-icon.swift ICON-1024.png OUT.png\n".data(using: .utf8)!)
    exit(1)
}

let size = 1024
let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: size, pixelsHigh: size, bitsPerSample: 8,
                           samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                           bytesPerRow: 0, bitsPerPixel: 0)!
NSGraphicsContext.saveGraphicsState()
NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
base.draw(in: NSRect(x: 0, y: 0, width: size, height: size))

/// The Bluetooth rune, centred at (cx, cy) in top-down coordinates, `h` half its height.
func rune(cx: CGFloat, cy: CGFloat, h: CGFloat) -> NSBezierPath {
    let w = h * 0.5
    let flip = { (x: CGFloat, y: CGFloat) in NSPoint(x: cx + x, y: CGFloat(size) - (cy + y)) }
    let p = NSBezierPath()
    p.move(to: flip(-w, -h / 2))
    p.line(to: flip(w, h / 2))
    p.line(to: flip(0, h))
    p.line(to: flip(0, -h))
    p.line(to: flip(w, -h / 2))
    p.line(to: flip(-w, h / 2))
    return p
}

let path = rune(cx: 512, cy: 478, h: 100)
path.lineWidth = 30
path.lineCapStyle = .round
path.lineJoinStyle = .round
NSColor(srgbRed: 0xE8 / 255.0, green: 0xEB / 255.0, blue: 0xEF / 255.0, alpha: 1).setStroke()
path.stroke()
NSGraphicsContext.restoreGraphicsState()

try! rep.representation(using: .png, properties: [:])!.write(to: URL(fileURLWithPath: args[2]))
