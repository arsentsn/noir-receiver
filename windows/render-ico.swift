// Renders app.ico: the Mac icon's ground and mark (../RenderIcon.swift), filling the tile, since
// Windows draws no margin or shadow of its own around one. Needs a Mac; the result is committed.
//
//   swiftc -parse-as-library ../BlindsGlyph.swift render-ico.swift -o /tmp/render-ico && /tmp/render-ico app.ico

import AppKit

@main
struct RenderIco {
    static func main() throws {
        let images = [16, 20, 24, 32, 40, 48, 64, 256].map { ($0, render($0)) }
        // ICONDIR, then a 16-byte entry each, then the PNGs.
        var head = Data([0, 0, 1, 0, UInt8(images.count), 0])
        var body = Data()
        for (px, png) in images {
            let side = UInt8(px % 256)  // 0 means 256
            head.append(contentsOf: [side, side, 0, 0, 1, 0, 32, 0])
            for value in [png.count, 6 + 16 * images.count + body.count] {
                withUnsafeBytes(of: UInt32(value).littleEndian) { head.append(contentsOf: $0) }
            }
            body.append(png)
        }
        try (head + body).write(to: URL(fileURLWithPath: CommandLine.arguments[1]))
    }

    static func render(_ px: Int) -> Data {
        let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px,
                                   bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
                                   isPlanar: false, colorSpaceName: .deviceRGB,
                                   bytesPerRow: 0, bitsPerPixel: 0)!
        let ctx = NSGraphicsContext(bitmapImageRep: rep)!.cgContext
        let tile = CGRect(x: 0, y: 0, width: px, height: px)
        let radius = CGFloat(px) * 0.2
        ctx.addPath(CGPath(roundedRect: tile, cornerWidth: radius, cornerHeight: radius, transform: nil))
        ctx.clip()
        let ground = CGGradient(colorsSpace: CGColorSpaceCreateDeviceRGB(), colors: [
            CGColor(red: 0x26 / 255.0, green: 0x26 / 255.0, blue: 0x2C / 255.0, alpha: 1),
            CGColor(red: 0, green: 0, blue: 0, alpha: 1),
        ] as CFArray, locations: [0, 1])!
        ctx.drawLinearGradient(ground, start: CGPoint(x: 0, y: px), end: .zero, options: [])
        let ink = CGColor(red: 0xF0 / 255.0, green: 0xF1 / 255.0, blue: 0xF3 / 255.0, alpha: 1)
        ctx.setFillColor(ink)
        // The heavier cut where the closed bars would be under a pixel.
        BlindsGlyph.draw(in: ctx, rect: tile, scale: 0.72, cut: px < 64 ? .compensated : .display,
                         grade: ink)
        return rep.representation(using: .png, properties: [:])!
    }
}
