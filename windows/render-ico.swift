// Renders app.ico: the Mac icon's ground and mark (../RenderIcon.swift), filling the tile, since
// Windows draws no margin or shadow of its own around one. Needs a Mac; the result is committed.
//
//   swiftc -parse-as-library ../BlindsGlyph.swift render-ico.swift -o /tmp/render-ico && /tmp/render-ico app.ico

import AppKit

@main
struct RenderIco {
    static func main() throws {
        let images = [16, 20, 24, 32, 40, 48, 64, 256].map { ($0, render($0)) }
        // ICONDIR, then a 16-byte entry each, then the images.
        var head = Data([0, 0, 1, 0, UInt8(images.count), 0])
        var body = Data()
        for (px, image) in images {
            let side = UInt8(px % 256)  // 0 means 256
            head.append(contentsOf: [side, side, 0, 0, 1, 0, 32, 0])
            for value in [image.count, 6 + 16 * images.count + body.count] {
                withUnsafeBytes(of: UInt32(value).littleEndian) { head.append(contentsOf: $0) }
            }
            body.append(image)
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
        return px == 256 ? rep.representation(using: .png, properties: [:])! : bitmap(rep, px)
    }

    /// The old icon format: 32-bit BGRA from the bottom row up, then a mask. Only 256 is a PNG,
    /// as is usual: not everything that reads an .exe's icon takes a small one as a PNG.
    static func bitmap(_ rep: NSBitmapImageRep, _ px: Int) -> Data {
        var out = Data()
        func put(_ value: UInt32) { withUnsafeBytes(of: value.littleEndian) { out.append(contentsOf: $0) } }
        // BITMAPINFOHEADER. The height counts the mask too; planes 1, 32 bits.
        let header: [UInt32] = [40, UInt32(px), UInt32(px * 2), 1 | 32 << 16, 0, 0, 0, 0, 0, 0]
        header.forEach(put)
        var mask = Data()
        for y in (0..<px).reversed() {
            var row = [UInt8](repeating: 0, count: (px + 31) / 32 * 4)
            for x in 0..<px {
                let p = rep.bitmapData! + y * rep.bytesPerRow + x * 4
                let alpha = Int(p[3])
                // Stored premultiplied; an icon is not.
                let straight = { (c: UInt8) in alpha == 0 ? 0 : UInt8(min(255, (Int(c) * 255 + alpha / 2) / alpha)) }
                out.append(contentsOf: [straight(p[2]), straight(p[1]), straight(p[0]), p[3]])
                if alpha == 0 { row[x / 8] |= 0x80 >> UInt8(x % 8) }
            }
            mask.append(contentsOf: row)
        }
        return out + mask
    }
}
