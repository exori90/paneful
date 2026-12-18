//! The app's icon, drawn in code: three panes side by side in the accent colour.

/// Square RGBA pixels, `size` by `size`.
pub fn rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let accent = [0x2F, 0x7D, 0xE1, 0xFF];
    let light = [0xE8, 0xF0, 0xFC, 0xFF];
    let mut out = vec![0u8; (size * size * 4) as usize];
    let (top, bottom) = (s * 0.18, s * 0.82);
    let (left, right) = (s * 0.06, s * 0.94);
    let gap = (s * 0.06).max(1.0);
    let pane = (right - left - 2.0 * gap) / 3.0;
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            if fy < top || fy > bottom || fx < left || fx > right {
                continue;
            }
            let along = fx - left;
            let i = (along / (pane + gap)) as usize;
            let in_pane = along - i as f32 * (pane + gap) <= pane;
            if !in_pane {
                continue;
            }
            // A title bar on each pane.
            let colour = if fy < top + s * 0.12 || i == 1 { accent } else { light };
            let at = ((y * size + x) * 4) as usize;
            out[at..at + 4].copy_from_slice(&colour);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn has_the_right_size() {
        assert_eq!(super::rgba(32).len(), 32 * 32 * 4);
    }
}
