use anyhow::{Context, Result};
use keel_core::ImageEncoding;
use tiny_skia::Pixmap;

/// Encode a `tiny_skia::Pixmap` in the hardware format required by `encoding`.
pub fn encode_for_deck(
    pixmap: &Pixmap,
    encoding: ImageEncoding,
    jpeg_quality: u8,
) -> Result<Vec<u8>> {
    match encoding {
        ImageEncoding::Jpeg => encode_jpeg(pixmap, jpeg_quality),
        ImageEncoding::BmpRotated90 => Ok(encode_mini_bmp(pixmap)),
    }
}

/// Encode a `Pixmap` (premultiplied RGBA) to baseline JPEG.
///
/// Uses a zero-copy `ColorType::Rgba` fast path whenever every pixel is opaque
/// (which holds for all rendered Stream Deck tiles and screens), avoiding an
/// intermediate RGB buffer allocation and full-frame demultiply pass.
pub fn encode_jpeg(pixmap: &Pixmap, quality: u8) -> Result<Vec<u8>> {
    let w = pixmap.width() as u16;
    let h = pixmap.height() as u16;
    let mut out = Vec::with_capacity(((pixmap.width() * pixmap.height()) / 8) as usize);
    let encoder = jpeg_encoder::Encoder::new(&mut out, quality);

    let all_opaque = pixmap.pixels().iter().all(|px| px.alpha() == 255);
    if all_opaque {
        encoder
            .encode(pixmap.data(), w, h, jpeg_encoder::ColorType::Rgba)
            .context("JPEG encoding failed")?;
    } else {
        let mut rgb = Vec::with_capacity((pixmap.width() * pixmap.height() * 3) as usize);
        for px in pixmap.pixels() {
            let c = px.demultiply();
            rgb.push(c.red());
            rgb.push(c.green());
            rgb.push(c.blue());
        }
        encoder
            .encode(&rgb, w, h, jpeg_encoder::ColorType::Rgb)
            .context("JPEG encoding failed")?;
    }
    Ok(out)
}

/// Encode a `Pixmap` as a 24-bit bottom-up BMP rotated 90° counter-clockwise + flipped
/// (the native orientation expected by Elgato Stream Deck Mini `0fd9:0063`).
#[must_use]
pub fn encode_mini_bmp(pixmap: &Pixmap) -> Vec<u8> {
    let w = pixmap.width() as usize;
    let h = pixmap.height() as usize;
    // Output dimensions are swapped (h × w), for square 80×80 this is still 80×80.
    let out_w = h;
    let out_h = w;
    let row_stride = (out_w * 3).div_ceil(4) * 4;
    let pixel_bytes = row_stride * out_h;
    let file_size = 54 + pixel_bytes;

    let mut buf = vec![0u8; file_size];
    // BITMAPFILEHEADER (14 bytes)
    buf[0] = b'B';
    buf[1] = b'M';
    buf[2..6].copy_from_slice(&(file_size as u32).to_le_bytes());
    buf[10..14].copy_from_slice(&54u32.to_le_bytes());

    // BITMAPINFOHEADER (40 bytes)
    buf[14..18].copy_from_slice(&40u32.to_le_bytes());
    buf[18..22].copy_from_slice(&(out_w as i32).to_le_bytes());
    buf[22..26].copy_from_slice(&(out_h as i32).to_le_bytes());
    buf[26..28].copy_from_slice(&1u16.to_le_bytes()); // planes
    buf[28..30].copy_from_slice(&24u16.to_le_bytes()); // 24-bit BGR
    buf[34..38].copy_from_slice(&(pixel_bytes as u32).to_le_bytes());

    // Stream Deck Mini displays BMP rows rotated 90° CW; in bottom-up BMP order,
    // mapping `src_x = w - 1 - out_row` and `src_y = out_col` renders upright and left-to-right
    // on the physical Mini panel.
    let pixels = pixmap.pixels();
    for out_row in 0..out_h {
        let row_off = 54 + out_row * row_stride;
        let src_x = w - 1 - out_row;
        for out_col in 0..out_w {
            let src_y = out_col;
            let px = pixels[src_y * w + src_x].demultiply();
            let off = row_off + out_col * 3;
            buf[off] = px.blue();
            buf[off + 1] = px.green();
            buf[off + 2] = px.red();
        }
    }

    buf
}

/// Encode a `Pixmap` to PNG (for `keel preview`).
pub fn encode_png(pixmap: &Pixmap) -> Result<Vec<u8>> {
    pixmap.encode_png().context("PNG encoding failed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::Color;

    #[test]
    fn encodes_jpeg_and_mini_bmp() {
        let mut pm = Pixmap::new(80, 80).unwrap();
        pm.fill(Color::from_rgba8(0x7a, 0xa2, 0xf7, 0xff));

        let jpg = encode_jpeg(&pm, 90).unwrap();
        assert!(jpg.starts_with(&[0xff, 0xd8])); // JPEG SOI

        let bmp = encode_mini_bmp(&pm);
        assert_eq!(bmp.len(), 54 + 80 * 80 * 3);
        assert_eq!(&bmp[0..2], b"BM");
        // Top-right source pixel (x=79, y=0) lands at out_row=0, out_col=0
        let mut corner_pm = Pixmap::new(80, 80).unwrap();
        corner_pm.fill(Color::BLACK);
        corner_pm.pixels_mut()[79] =
            tiny_skia::PremultipliedColorU8::from_rgba(255, 0, 0, 255).unwrap();
        let corner_bmp = encode_mini_bmp(&corner_pm);
        assert_eq!(&corner_bmp[54..57], &[0, 0, 255]); // BGR red at (out_row=0, out_col=0)
    }
}
