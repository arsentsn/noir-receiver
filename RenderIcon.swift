// Renders AppIcon.icns for the bundle: the Blinds in white on the black macOS
// squircle (Big Sur grid: 824/1024 content, ~22.5% corner radius), in the "Mac finish"
// chosen on 2026-11-05 (noir-player's `branding/receiver-icon.html`). Run by build.sh;
// compiled together with BlindsGlyph.swift, never into the app.

import AppKit

@main
struct RenderIcon {
    static func main() throws {
        let iconset = "AppIcon.iconset"
        try? FileManager.default.removeItem(atPath: iconset)
        try FileManager.default.createDirectory(atPath: iconset, withIntermediateDirectories: true)

        // (filename base, point size, pixel scale)
        let entries: [(String, Int, Int)] = [
            ("icon_16x16", 16, 1), ("icon_16x16@2x", 16, 2),
            ("icon_32x32", 32, 1), ("icon_32x32@2x", 32, 2),
            ("icon_128x128", 128, 1), ("icon_128x128@2x", 128, 2),
            ("icon_256x256", 256, 1), ("icon_256x256@2x", 256, 2),
            ("icon_512x512", 512, 1), ("icon_512x512@2x", 512, 2),
        ]
        for (name, pt, scale) in entries {
            let px = pt * scale
            let png = render(px: px)
            try png.write(to: URL(fileURLWithPath: "\(iconset)/\(name).png"))
        }

        let iconutil = Process()
        iconutil.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
        iconutil.arguments = ["-c", "icns", iconset, "-o", "AppIcon.icns"]
        try iconutil.run()
        iconutil.waitUntilExit()
        guard iconutil.terminationStatus == 0 else {
            fatalError("iconutil failed")
        }
        try? FileManager.default.removeItem(atPath: iconset)
        print("rendered AppIcon.icns")
    }

    static func render(px: Int) -> Data {
        let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px,
                                   bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
                                   isPlanar: false, colorSpaceName: .deviceRGB,
                                   bytesPerRow: 0, bitsPerPixel: 0)!
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
        let ctx = NSGraphicsContext.current!.cgContext
        let size = CGFloat(px)

        // Big Sur icon grid: content squircle is 824/1024 of the canvas. Every length below is
        // in those 1024 units, times `u`.
        let u = size / 1024
        let inset = 100 * u
        let content = CGRect(x: inset, y: inset, width: size - 2 * inset, height: size - 2 * inset)
        let radius = content.width * 185.4 / 824.0
        let squircle = CGPath(roundedRect: content, cornerWidth: radius, cornerHeight: radius, transform: nil)
        let space = CGColorSpaceCreateDeviceRGB()

        // The grid's drop shadow, cast by a plain black copy: a shadow set while the gradient
        // draws would be cast by nothing, since a gradient fill is not a shape. y-up, so down
        // is negative.
        ctx.saveGState()
        ctx.setShadow(offset: CGSize(width: 0, height: -12 * u), blur: 28 * u,
                      color: CGColor(red: 0, green: 0, blue: 0, alpha: 0.35))
        ctx.addPath(squircle)
        ctx.setFillColor(CGColor(red: 0, green: 0, blue: 0, alpha: 1))
        ctx.fillPath()
        ctx.restoreGState()

        // A ground that lifts toward the top, #26262C to black, as native icons carry.
        ctx.saveGState()
        ctx.addPath(squircle)
        ctx.clip()
        let ground = CGGradient(colorsSpace: space, colors: [
            CGColor(red: 0x26 / 255.0, green: 0x26 / 255.0, blue: 0x2C / 255.0, alpha: 1),
            CGColor(red: 0, green: 0, blue: 0, alpha: 1),
        ] as CFArray, locations: [0, 1])!
        ctx.drawLinearGradient(ground, start: CGPoint(x: 0, y: content.maxY),
                               end: CGPoint(x: 0, y: content.minY), options: [])
        ctx.restoreGState()

        // A hairline of light on the rim, fading out a quarter of the way down: stroke the
        // squircle, clip to the stroke, and lay a white ramp over it.
        let rimRect = content.insetBy(dx: 2 * u, dy: 2 * u)
        let rim = CGPath(roundedRect: rimRect, cornerWidth: radius - 2 * u, cornerHeight: radius - 2 * u,
                         transform: nil)
        ctx.saveGState()
        ctx.addPath(rim.copy(strokingWithWidth: 4 * u, lineCap: .butt, lineJoin: .miter, miterLimit: 10))
        ctx.clip()
        let light = CGGradient(colorsSpace: space, colors: [
            CGColor(red: 1, green: 1, blue: 1, alpha: 0.22),
            CGColor(red: 1, green: 1, blue: 1, alpha: 0),
        ] as CFArray, locations: [0, 1])!
        ctx.drawLinearGradient(light, start: CGPoint(x: 0, y: rimRect.maxY),
                               end: CGPoint(x: 0, y: rimRect.maxY - rimRect.height * 0.25), options: [])
        ctx.restoreGState()

        // 0.64 of the content, not the Android launcher's 0.50: a launcher masks and crops its
        // icon, macOS shows the whole tile, and at 0.50 the mark read small beside its Dock
        // neighbours. Same ink, and the same tonal grade, because this is ink on its own ground
        // rather than a template the system re-colours. The popover and menu-bar marks stay
        // flat for exactly that reason; see BlindsGlyph's `grade` note.
        let ink = CGColor(red: 0xF0 / 255.0, green: 0xF1 / 255.0, blue: 0xF3 / 255.0, alpha: 1)
        ctx.setFillColor(ink)
        BlindsGlyph.draw(in: ctx, rect: content, scale: 0.64, grade: ink)

        NSGraphicsContext.restoreGraphicsState()
        return rep.representation(using: .png, properties: [:])!
    }
}
