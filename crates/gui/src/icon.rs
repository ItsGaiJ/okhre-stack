// SPDX-License-Identifier: GPL-3.0-or-later

//! The app icon's frames, read from the `okhre.ico` every program carries,
//! for the notification area.

use slint::{Image, Rgba8Pixel, SharedPixelBuffer};

const ICO: &[u8] = include_bytes!("../../../assets/okhre.ico");

/// The frame drawn for `side` pixels, or the nearest larger one; the
/// largest when none is larger.
pub fn frame(side: u32) -> Option<Image> {
    let (side, rgba) = bitmap(ICO, side)?;
    let buffer = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&rgba, side, side);
    Some(Image::from_rgba8(buffer))
}

/// A 32-bit bitmap frame of an .ico file: its side and its pixels, top row
/// first, as RGBA. PNG frames are left out.
fn bitmap(ico: &[u8], wanted: u32) -> Option<(u32, Vec<u8>)> {
    let count = usize::from(u16::from_le_bytes(ico.get(4..6)?.try_into().ok()?));
    let mut frames: Vec<(u32, usize)> = Vec::new();
    for index in 0..count {
        let entry = ico.get(6 + 16 * index..22 + 16 * index)?;
        let side = match entry[0] {
            0 => 256,
            side => u32::from(side),
        };
        let offset = usize::try_from(u32::from_le_bytes(entry[12..16].try_into().ok()?)).ok()?;
        let header = ico.get(offset..offset + 40)?;
        let bit_count = u16::from_le_bytes(header[14..16].try_into().ok()?);
        if header[0..4] == [40, 0, 0, 0] && bit_count == 32 {
            frames.push((side, offset));
        }
    }
    let (side, offset) = frames
        .iter()
        .filter(|(side, _)| *side >= wanted)
        .min_by_key(|(side, _)| *side)
        .or_else(|| frames.iter().max_by_key(|(side, _)| *side))
        .copied()?;
    let width = usize::try_from(side).ok()?;
    let pixels = ico.get(offset + 40..offset + 40 + width * width * 4)?;
    let mut rgba = Vec::with_capacity(pixels.len());
    // Rows are stored bottom up, as BGRA.
    for row in pixels.chunks_exact(width * 4).rev() {
        for [b, g, r, a] in row.as_chunks::<4>().0 {
            rgba.extend_from_slice(&[*r, *g, *b, *a]);
        }
    }
    Some((side, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_size_gets_the_frame_drawn_for_it_or_the_next_larger() {
        for (wanted, side) in [(16, 16), (18, 20), (24, 24), (30, 32), (48, 48), (60, 64)] {
            assert_eq!(bitmap(ICO, wanted).unwrap().0, side, "{wanted}");
        }
        // 256 px is a PNG frame.
        assert_eq!(bitmap(ICO, 200).unwrap().0, 64);
    }

    #[test]
    fn pixels_are_rgba_top_row_first() {
        let (side, rgba) = bitmap(ICO, 16).unwrap();
        assert_eq!(rgba.len(), 16 * 16 * 4);
        let pixel = |x: u32, y: u32| {
            let at = usize::try_from((y * side + x) * 4).unwrap();
            [rgba[at], rgba[at + 1], rgba[at + 2], rgba[at + 3]]
        };
        // The rounded corner is clear but for the renderer's faint edge; the
        // tile's ochre fills its edge, and the top bar sits in the upper half.
        assert!(pixel(0, 0)[3] <= 2);
        assert_eq!(pixel(8, 0), [0xa3, 0x4e, 0x0a, 0xff]);
        assert_eq!(pixel(8, 4), [0xf9, 0xbb, 0x74, 0xff]);
    }
}
