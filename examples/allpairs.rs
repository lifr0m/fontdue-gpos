use fontdue::{Font, FontSettings};
use fontdue_gpos::Gpos;
fn main() {
    let path = std::env::args().nth(1).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    let font = Font::from_bytes(bytes.as_slice(), FontSettings::default()).unwrap();
    let Some(gpos) = Gpos::from_font_bytes(&bytes, 0).unwrap() else { return };
    for a in '!'..='~' { for b in '!'..='~' {
        let (ga, gb) = (font.lookup_glyph_index(a), font.lookup_glyph_index(b));
        if ga == 0 || gb == 0 { continue }
        if let Some(k) = gpos.kern(ga, gb) { if k != 0 { println!("{} {} {}", a as u32, b as u32, k); } }
    }}
}
