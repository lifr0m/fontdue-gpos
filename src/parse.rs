//! Low-level, bounds-checked big-endian reading of the OpenType structures.

use crate::{Error, GposOptions, PairAdjustment, ValueRecord};

/// A four-byte OpenType tag.
pub type Tag = [u8; 4];

/// Makes a tag from a byte string literal, e.g. `tag(b"kern")`.
pub const fn tag(bytes: &[u8; 4]) -> Tag {
    *bytes
}

#[derive(Clone, Copy)]
pub struct Reader<'a> {
    data: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Reader { data }
    }

    pub fn u16(&self, at: usize) -> Option<u16> {
        let b = self.data.get(at..at.checked_add(2)?)?;
        Some(u16::from_be_bytes([b[0], b[1]]))
    }

    pub fn i16(&self, at: usize) -> Option<i16> {
        self.u16(at).map(|v| v as i16)
    }

    pub fn u32(&self, at: usize) -> Option<u32> {
        let b = self.data.get(at..at.checked_add(4)?)?;
        Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn tag(&self, at: usize) -> Option<Tag> {
        let b = self.data.get(at..at.checked_add(4)?)?;
        Some([b[0], b[1], b[2], b[3]])
    }

    /// Offset16 relative to `base`; `None` for a null offset.
    fn offset16(&self, base: usize, at: usize) -> Option<usize> {
        match self.u16(at)? {
            0 => None,
            off => base.checked_add(off as usize),
        }
    }
}

// ---------------------------------------------------------------------------
// Font file / table directory
// ---------------------------------------------------------------------------

pub fn find_table(data: &[u8], collection_index: u32, wanted: Tag) -> Result<Option<&[u8]>, Error> {
    let r = Reader::new(data);
    let mut dir = 0usize;
    if r.tag(0) == Some(*b"ttcf") {
        let count = r.u32(8).ok_or(Error::NotAFont)?;
        if collection_index >= count {
            return Err(Error::BadCollectionIndex);
        }
        dir = r.u32(12 + 4 * collection_index as usize).ok_or(Error::NotAFont)? as usize;
    }
    let version = r.u32(dir).ok_or(Error::NotAFont)?;
    if !matches!(version, 0x0001_0000 | 0x4F54_544F /* OTTO */ | 0x7472_7565 /* true */) {
        return Err(Error::NotAFont);
    }
    let num_tables = r.u16(dir + 4).ok_or(Error::NotAFont)? as usize;
    for i in 0..num_tables {
        let rec = dir + 12 + i * 16;
        if r.tag(rec).ok_or(Error::NotAFont)? == wanted {
            let offset = r.u32(rec + 8).ok_or(Error::NotAFont)? as usize;
            let length = r.u32(rec + 12).ok_or(Error::NotAFont)? as usize;
            let end = offset.checked_add(length).ok_or(Error::Malformed("table bounds"))?;
            return data.get(offset..end).map(Some).ok_or(Error::Malformed("table bounds"));
        }
    }
    Ok(None)
}

// ---------------------------------------------------------------------------
// Script list / feature list -> lookup indices
// ---------------------------------------------------------------------------

/// Feature indices of a script's language system (default or a named one).
fn langsys_features(r: &Reader, script_list: usize, script: Tag, lang: Option<Tag>) -> Option<Vec<u16>> {
    let count = r.u16(script_list)? as usize;
    let script_off = (0..count).find_map(|i| {
        let rec = script_list + 2 + i * 6;
        (r.tag(rec)? == script).then(|| r.offset16(script_list, rec + 4)).flatten()
    })?;

    let mut langsys = None;
    if let Some(lang) = lang {
        let n = r.u16(script_off + 2)? as usize;
        langsys = (0..n).find_map(|i| {
            let rec = script_off + 4 + i * 6;
            (r.tag(rec)? == lang).then(|| r.offset16(script_off, rec + 4)).flatten()
        });
    }
    let langsys = langsys.or_else(|| r.offset16(script_off, script_off))?;

    let required = r.u16(langsys + 2)?;
    let n = r.u16(langsys + 4)? as usize;
    let mut out: Vec<u16> = (0..n).filter_map(|i| r.u16(langsys + 6 + i * 2)).collect();
    if required != 0xFFFF {
        out.push(required);
    }
    Some(out)
}

/// Lookup indices of the feature at `feature_index` if its tag matches.
fn feature_lookups(r: &Reader, feature_list: usize, feature_index: u16, wanted: Tag, out: &mut Vec<u16>) -> Option<()> {
    let rec = feature_list + 2 + feature_index as usize * 6;
    if r.tag(rec)? != wanted {
        return Some(());
    }
    let feature = r.offset16(feature_list, rec + 4)?;
    let n = r.u16(feature + 2)? as usize;
    out.extend((0..n).filter_map(|i| r.u16(feature + 4 + i * 2)));
    Some(())
}

pub fn select_lookups(r: &Reader, script_list: usize, feature_list: usize, opt: &GposOptions) -> Option<Vec<u16>> {
    let feature_count = r.u16(feature_list)?;
    let mut out = Vec::new();

    // An explicit script restricts the lookups to that script's language system.
    if let (Some(script), true) = (opt.script, script_list != 0)
        && let Some(features) = langsys_features(r, script_list, script, opt.language)
    {
        for f in features.into_iter().filter(|&f| f < feature_count) {
            feature_lookups(r, feature_list, f, opt.feature, &mut out);
        }
        return Some(out);
    }

    // Default (or unknown script): every feature with the requested tag. Fonts
    // often split kerning across scripts (e.g. DFLT and latn use different
    // lookups), and fontdue does not know the script of the text.
    for f in 0..feature_count {
        feature_lookups(r, feature_list, f, opt.feature, &mut out);
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Lookup list -> pair positioning subtables
// ---------------------------------------------------------------------------

const PAIR_ADJUSTMENT: u16 = 2;
const EXTENSION: u16 = 9;

pub fn pair_subtables(r: &Reader, lookup_list: usize, index: u16) -> Option<Vec<usize>> {
    let count = r.u16(lookup_list)?;
    if index >= count {
        return Some(Vec::new());
    }
    let lookup = r.offset16(lookup_list, lookup_list + 2 + index as usize * 2)?;
    let kind = r.u16(lookup)?;
    let n = r.u16(lookup + 4)? as usize;
    let mut out = Vec::new();
    for i in 0..n {
        let Some(mut sub) = r.offset16(lookup, lookup + 6 + i * 2) else { continue };
        let mut sub_kind = kind;
        if kind == EXTENSION {
            if r.u16(sub)? != 1 {
                continue;
            }
            sub_kind = r.u16(sub + 2)?;
            sub = sub.checked_add(r.u32(sub + 4)? as usize)?;
        }
        if sub_kind == PAIR_ADJUSTMENT && matches!(r.u16(sub), Some(1 | 2)) {
            out.push(sub);
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// Coverage, class definitions, value records
// ---------------------------------------------------------------------------

fn coverage_index(r: &Reader, cov: usize, glyph: u16) -> Option<u16> {
    match r.u16(cov)? {
        1 => {
            let n = r.u16(cov + 2)? as usize;
            let (mut lo, mut hi) = (0usize, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let g = r.u16(cov + 4 + mid * 2)?;
                match g.cmp(&glyph) {
                    std::cmp::Ordering::Less => lo = mid + 1,
                    std::cmp::Ordering::Greater => hi = mid,
                    std::cmp::Ordering::Equal => return Some(mid as u16),
                }
            }
            None
        }
        2 => {
            let n = r.u16(cov + 2)? as usize;
            let (mut lo, mut hi) = (0usize, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let rec = cov + 4 + mid * 6;
                let (start, end) = (r.u16(rec)?, r.u16(rec + 2)?);
                if glyph < start {
                    hi = mid;
                } else if glyph > end {
                    lo = mid + 1;
                } else {
                    return Some(r.u16(rec + 4)?.wrapping_add(glyph - start));
                }
            }
            None
        }
        _ => None,
    }
}

fn class_of(r: &Reader, class_def: usize, glyph: u16) -> u16 {
    (|| match r.u16(class_def)? {
        1 => {
            let start = r.u16(class_def + 2)?;
            let n = r.u16(class_def + 4)?;
            let i = glyph.checked_sub(start)?;
            if i >= n {
                return None;
            }
            r.u16(class_def + 6 + i as usize * 2)
        }
        2 => {
            let n = r.u16(class_def + 2)? as usize;
            let (mut lo, mut hi) = (0usize, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let rec = class_def + 4 + mid * 6;
                let (start, end) = (r.u16(rec)?, r.u16(rec + 2)?);
                if glyph < start {
                    hi = mid;
                } else if glyph > end {
                    lo = mid + 1;
                } else {
                    return r.u16(rec + 4);
                }
            }
            None
        }
        _ => None,
    })()
    .unwrap_or(0) // glyphs not listed are class 0
}

fn value_record_size(format: u16) -> usize {
    (format & 0x00FF).count_ones() as usize * 2
}

fn read_value_record(r: &Reader, at: usize, format: u16) -> Option<ValueRecord> {
    let mut v = ValueRecord::default();
    let mut pos = at;
    let mut field = |bit: u16, slot: &mut i16| -> Option<()> {
        if format & bit != 0 {
            *slot = r.i16(pos)?;
            pos += 2;
        }
        Some(())
    };
    field(0x0001, &mut v.x_placement)?;
    field(0x0002, &mut v.y_placement)?;
    field(0x0004, &mut v.x_advance)?;
    field(0x0008, &mut v.y_advance)?;
    // 0x0010..0x0080: device/variation offsets, skipped.
    Some(v)
}

// ---------------------------------------------------------------------------
// PairPos application
// ---------------------------------------------------------------------------

/// Applies one PairPos subtable. `None` means the subtable does not apply and
/// the next subtable of the same lookup should be tried.
pub fn apply_pair(r: &Reader, sub: usize, left: u16, right: u16) -> Option<PairAdjustment> {
    let format = r.u16(sub)?;
    let coverage = r.offset16(sub, sub + 2)?;
    let cov_index = coverage_index(r, coverage, left)?;
    let vf1 = r.u16(sub + 4)?;
    let vf2 = r.u16(sub + 6)?;
    let (s1, s2) = (value_record_size(vf1), value_record_size(vf2));

    match format {
        1 => {
            let set_count = r.u16(sub + 8)?;
            if cov_index >= set_count {
                return None;
            }
            let set = r.offset16(sub, sub + 10 + cov_index as usize * 2)?;
            let n = r.u16(set)? as usize;
            let rec_size = 2 + s1 + s2;
            let (mut lo, mut hi) = (0usize, n);
            while lo < hi {
                let mid = (lo + hi) / 2;
                let rec = set + 2 + mid * rec_size;
                let second = r.u16(rec)?;
                match second.cmp(&right) {
                    std::cmp::Ordering::Less => lo = mid + 1,
                    std::cmp::Ordering::Greater => hi = mid,
                    std::cmp::Ordering::Equal => {
                        return Some(PairAdjustment {
                            first: read_value_record(r, rec + 2, vf1)?,
                            second: read_value_record(r, rec + 2 + s1, vf2)?,
                        });
                    }
                }
            }
            None
        }
        2 => {
            let class_def1 = r.offset16(sub, sub + 8)?;
            let class_def2 = r.offset16(sub, sub + 10)?;
            let class1_count = r.u16(sub + 12)?;
            let class2_count = r.u16(sub + 14)?;
            let c1 = class_of(r, class_def1, left);
            let c2 = class_of(r, class_def2, right);
            if c1 >= class1_count || c2 >= class2_count {
                return None;
            }
            let rec_size = s1 + s2;
            let rec = sub + 16 + (c1 as usize * class2_count as usize + c2 as usize) * rec_size;
            Some(PairAdjustment {
                first: read_value_record(r, rec, vf1)?,
                second: read_value_record(r, rec + s1, vf2)?,
            })
        }
        _ => None,
    }
}
