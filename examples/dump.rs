use fontdue::{Font, FontSettings};
use fontdue_gpos::{FontGposExt, Gpos};

fn main() {
    let path = std::env::args().nth(1).expect("font path");
    let pairs = std::env::args().nth(2).unwrap_or("AV,To,Ta,VA,LT,Yo,WA,AT,av".into());
    let bytes = std::fs::read(&path).unwrap();
    let font = Font::from_bytes(bytes.as_slice(), FontSettings::default()).unwrap();
    let gpos = Gpos::from_font_bytes(&bytes, 0).unwrap().expect("no GPOS");
    println!("{gpos:?}");
    for p in pairs.split(',') {
        let mut c = p.chars();
        let (a, b) = (c.next().unwrap(), c.next().unwrap());
        let (ga, gb) = (font.lookup_glyph_index(a), font.lookup_glyph_index(b));
        println!("{p} {:?} {:?} legacy={:?}", gpos.kern(ga, gb), font.gpos_kern(&gpos, a, b, 1000.0 * 1.0), font.horizontal_kern(a, b, font.units_per_em()));
    }
}
