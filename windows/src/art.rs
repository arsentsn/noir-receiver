//! The phone's cover, decoded once, off the UI thread, to a small bitmap.
//!
//! JPEG only, because that is all the phone sends, and size-checked from the header before any
//! pixels are decoded: anything on the network can send one.

use zune_jpeg::zune_core::bytestream::ZCursor;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

/// Longest side kept. The popover draws it at 48, so this covers a 400% display.
const KEPT_SIDE: usize = 256;
/// Far larger than any cover a phone sends; a hostile header cannot claim more memory than this.
const MAX_SIDE: usize = 4096;

pub struct Art {
    pub width: u32,
    pub height: u32,
    /// BGRX, top row first, no padding.
    pub pixels: Vec<u8>,
    /// As it arrived, for Windows' own media card. Only ever bytes this has decoded.
    pub jpeg: Vec<u8>,
}

impl Art {
    pub fn decode(jpeg: &[u8]) -> Option<Art> {
        if !jpeg.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return None;
        }
        let options = DecoderOptions::default()
            .set_max_width(MAX_SIDE)
            .set_max_height(MAX_SIDE)
            .jpeg_set_out_colorspace(ColorSpace::RGB);
        let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
        let rgb = decoder.decode().ok()?;
        let info = decoder.info()?;
        let (w, h) = (info.width as usize, info.height as usize);
        if w == 0 || h == 0 || rgb.len() < w * h * 3 {
            return None;
        }
        let longest = w.max(h);
        let (tw, th) = if longest <= KEPT_SIDE {
            (w, h)
        } else {
            ((w * KEPT_SIDE / longest).max(1), (h * KEPT_SIDE / longest).max(1))
        };
        Some(Art {
            width: tw as u32,
            height: th as u32,
            pixels: shrink(&rgb, w, h, tw, th),
            jpeg: jpeg.to_vec(),
        })
    }
}

/// Each target pixel is the mean of the source pixels it covers.
fn shrink(rgb: &[u8], w: usize, h: usize, tw: usize, th: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(tw * th * 4);
    for ty in 0..th {
        let (y0, y1) = (ty * h / th, ((ty + 1) * h / th).max(ty * h / th + 1));
        for tx in 0..tw {
            let (x0, x1) = (tx * w / tw, ((tx + 1) * w / tw).max(tx * w / tw + 1));
            let mut sum = [0u32; 3];
            for y in y0..y1 {
                for px in rgb[(y * w + x0) * 3..(y * w + x1) * 3].chunks_exact(3) {
                    for c in 0..3 {
                        sum[c] += px[c] as u32;
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            out.extend([(sum[2] / n) as u8, (sum[1] / n) as u8, (sum[0] / n) as u8, 255]);
        }
    }
    out
}
