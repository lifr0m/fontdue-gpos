use fontdue::layout::{CoordinateSystem, Layout, TextStyle};
use fontdue::{Font, FontSettings};
use fontdue_gpos::{kerned_glyphs, FontGposExt, Gpos};

const FONT: &str = "/usr/share/fonts/opentype/inter/Inter-Regular.otf";

#[test]
fn layout_kerning_shifts_following_glyphs() {
    let Ok(bytes) = std::fs::read(FONT) else { return };
    let font = Font::from_bytes(bytes.as_slice(), FontSettings::default()).unwrap();
    let gpos = Gpos::from_font_bytes(&bytes, 0).unwrap();
    let fonts = [font];
    let mut layout = Layout::new(CoordinateSystem::PositiveYDown);
    layout.append(&fonts, &TextStyle::new("AVA", 40.0, 0));
    let plain = layout.glyphs().clone();
    let kerned = kerned_glyphs(&layout, &fonts, &[gpos.clone()]);
    let k = fonts[0].gpos_kern(gpos.as_ref().unwrap(), 'A', 'V', 40.0).unwrap();
    assert!(k < 0.0);
    assert_eq!(kerned[0].x, plain[0].x);
    assert!((kerned[1].x - (plain[1].x + k)).abs() < 1e-4);
    assert!((kerned[2].x - (plain[2].x + 2.0 * k)).abs() < 1e-4);
}

#[test]
fn rejects_garbage() {
    assert!(Gpos::from_font_bytes(b"not a font at all", 0).is_err());
    assert!(Gpos::from_font_bytes(&[], 0).is_err());
}
