//! GPOS (OpenType glyph positioning) support for [`fontdue`].
//!
//! `fontdue` only reads the legacy `kern` table, and most modern fonts store
//! their kerning in GPOS. This crate parses the GPOS table from the same font
//! bytes you give to `fontdue`, and resolves pair positioning (lookup type 2,
//! and type 9 extensions that wrap it) for a chosen feature (by default `kern`).
//!
//! ```no_run
//! use fontdue::{Font, FontSettings};
//! use fontdue_gpos::{Gpos, FontGposExt};
//!
//! let bytes = std::fs::read("Inter.otf").unwrap();
//! let font = Font::from_bytes(bytes.as_slice(), FontSettings::default()).unwrap();
//! let gpos = Gpos::from_font_bytes(&bytes, 0).unwrap().unwrap();
//!
//! let kern_px = font.gpos_kern(&gpos, 'A', 'V', 32.0);
//! ```

mod parse;

use parse::{Reader, Tag};
use std::fmt;

pub use parse::tag;

/// An error while reading the font or its GPOS table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The data is not a TrueType/OpenType font or collection.
    NotAFont,
    /// The collection index is out of range.
    BadCollectionIndex,
    /// The GPOS table is truncated or has invalid offsets.
    Malformed(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotAFont => write!(f, "data is not an OpenType font"),
            Error::BadCollectionIndex => write!(f, "font collection index out of range"),
            Error::Malformed(what) => write!(f, "malformed GPOS table: {what}"),
        }
    }
}

impl std::error::Error for Error {}

/// A GPOS value record, in font units. Device/variation tables are ignored.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ValueRecord {
    pub x_placement: i16,
    pub y_placement: i16,
    pub x_advance: i16,
    pub y_advance: i16,
}

impl ValueRecord {
    fn add(&mut self, other: ValueRecord) {
        self.x_placement = self.x_placement.saturating_add(other.x_placement);
        self.y_placement = self.y_placement.saturating_add(other.y_placement);
        self.x_advance = self.x_advance.saturating_add(other.x_advance);
        self.y_advance = self.y_advance.saturating_add(other.y_advance);
    }

    pub fn is_zero(&self) -> bool {
        *self == ValueRecord::default()
    }
}

/// The adjustment for a pair of glyphs, in font units.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct PairAdjustment {
    /// Applied to the first (left) glyph.
    pub first: ValueRecord,
    /// Applied to the second (right) glyph.
    pub second: ValueRecord,
}

impl PairAdjustment {
    /// The horizontal kerning value: how much the pen moves after the first
    /// glyph, plus any horizontal shift of the second glyph.
    pub fn horizontal_kern(&self) -> i16 {
        self.first.x_advance.saturating_add(self.second.x_placement)
    }
}

/// Where the lookups come from.
#[derive(Debug, Clone, Copy)]
pub struct GposOptions {
    /// Script tag, e.g. `tag(b"latn")`. `None` (or a script the font lacks)
    /// uses every feature with the requested tag, across all scripts.
    pub script: Option<Tag>,
    /// Language system tag, e.g. `tag(b"TRK ")`. `None` uses the default.
    pub language: Option<Tag>,
    /// Feature tag. Defaults to `kern`.
    pub feature: Tag,
}

impl Default for GposOptions {
    fn default() -> Self {
        GposOptions { script: None, language: None, feature: tag(b"kern") }
    }
}

/// A parsed GPOS table, ready for pair kerning queries.
///
/// Holds a copy of the GPOS table bytes and the pre-resolved pair positioning
/// subtables, so it does not borrow the font data.
#[derive(Clone)]
pub struct Gpos {
    data: Vec<u8>,
    /// For each selected lookup (in lookup-list order), the offsets of its
    /// pair positioning subtables, relative to the start of `data`.
    lookups: Vec<Vec<usize>>,
}

impl fmt::Debug for Gpos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Gpos")
            .field("table_len", &self.data.len())
            .field("pair_lookups", &self.lookups.len())
            .finish()
    }
}

impl Gpos {
    /// Reads GPOS from font bytes with the default options (the `kern` feature).
    ///
    /// `collection_index` matches `fontdue::FontSettings::collection_index`.
    /// Returns `Ok(None)` if the font has no GPOS table.
    pub fn from_font_bytes(font_data: &[u8], collection_index: u32) -> Result<Option<Gpos>, Error> {
        Self::from_font_bytes_with(font_data, collection_index, GposOptions::default())
    }

    /// Reads GPOS from font bytes, selecting lookups with `options`.
    pub fn from_font_bytes_with(
        font_data: &[u8],
        collection_index: u32,
        options: GposOptions,
    ) -> Result<Option<Gpos>, Error> {
        match parse::find_table(font_data, collection_index, tag(b"GPOS"))? {
            Some(table) => Self::from_table(table, options).map(Some),
            None => Ok(None),
        }
    }

    /// Parses a raw GPOS table (for example one taken from another parser).
    pub fn from_table(table: &[u8], options: GposOptions) -> Result<Gpos, Error> {
        let r = Reader::new(table);
        let major = r.u16(0).ok_or(Error::Malformed("header"))?;
        if major != 1 {
            return Err(Error::Malformed("unsupported version"));
        }
        let script_list = r.u16(4).ok_or(Error::Malformed("header"))? as usize;
        let feature_list = r.u16(6).ok_or(Error::Malformed("header"))? as usize;
        let lookup_list = r.u16(8).ok_or(Error::Malformed("header"))? as usize;

        let mut indices = parse::select_lookups(&r, script_list, feature_list, &options)
            .ok_or(Error::Malformed("script or feature list"))?;
        indices.sort_unstable();
        indices.dedup();

        let mut lookups = Vec::new();
        for index in indices {
            let subtables = parse::pair_subtables(&r, lookup_list, index)
                .ok_or(Error::Malformed("lookup list"))?;
            if !subtables.is_empty() {
                lookups.push(subtables);
            }
        }
        Ok(Gpos { data: table.to_vec(), lookups })
    }

    /// True if no pair positioning lookups were found for the chosen feature.
    pub fn is_empty(&self) -> bool {
        self.lookups.is_empty()
    }

    /// The combined adjustment for two glyph indices, in font units, or `None`
    /// if no lookup covers the pair.
    ///
    /// Within one lookup the first matching subtable wins; results of separate
    /// lookups are added together, as a shaper would.
    pub fn pair_adjustment(&self, left: u16, right: u16) -> Option<PairAdjustment> {
        let r = Reader::new(&self.data);
        let mut total = PairAdjustment::default();
        let mut found = false;
        for subtables in &self.lookups {
            for &offset in subtables {
                if let Some(adj) = parse::apply_pair(&r, offset, left, right) {
                    total.first.add(adj.first);
                    total.second.add(adj.second);
                    found = true;
                    break;
                }
            }
        }
        found.then_some(total)
    }

    /// Horizontal kerning for two glyph indices, in font units.
    pub fn kern(&self, left: u16, right: u16) -> Option<i16> {
        self.pair_adjustment(left, right).map(|a| a.horizontal_kern())
    }
}

/// Adds GPOS kerning queries to [`fontdue::Font`].
pub trait FontGposExt {
    /// Scaled horizontal kerning for two characters, in pixels.
    fn gpos_kern(&self, gpos: &Gpos, left: char, right: char, px: f32) -> Option<f32>;

    /// Scaled horizontal kerning for two glyph indices, in pixels.
    fn gpos_kern_indexed(&self, gpos: &Gpos, left: u16, right: u16, px: f32) -> Option<f32>;

    /// GPOS kerning if present, otherwise fontdue's legacy `kern` table value.
    fn kern_any_indexed(&self, gpos: Option<&Gpos>, left: u16, right: u16, px: f32) -> Option<f32>;
}

impl FontGposExt for fontdue::Font {
    fn gpos_kern(&self, gpos: &Gpos, left: char, right: char, px: f32) -> Option<f32> {
        self.gpos_kern_indexed(gpos, self.lookup_glyph_index(left), self.lookup_glyph_index(right), px)
    }

    fn gpos_kern_indexed(&self, gpos: &Gpos, left: u16, right: u16, px: f32) -> Option<f32> {
        gpos.kern(left, right).map(|v| v as f32 * self.scale_factor(px))
    }

    fn kern_any_indexed(&self, gpos: Option<&Gpos>, left: u16, right: u16, px: f32) -> Option<f32> {
        gpos.and_then(|g| self.gpos_kern_indexed(g, left, right, px))
            .or_else(|| self.horizontal_kern_indexed(left, right, px))
    }
}

/// Returns the glyphs of a finished `fontdue` layout with kerning applied.
///
/// `gpos[i]` belongs to `fonts[i]` (the same order passed to
/// `Layout::append`). Fonts without GPOS fall back to their `kern` table.
/// Kerning is only applied between neighbouring glyphs on the same line that
/// share a font and size. Line breaks and alignment are not recomputed, so
/// lines can end up a few pixels narrower or wider than fontdue computed.
pub fn kerned_glyphs<U: Copy>(
    layout: &fontdue::layout::Layout<U>,
    fonts: &[fontdue::Font],
    gpos: &[Option<Gpos>],
) -> Vec<fontdue::layout::GlyphPosition<U>> {
    let mut glyphs = layout.glyphs().clone();
    let Some(lines) = layout.lines() else { return glyphs };
    for line in lines {
        if glyphs.is_empty() || line.glyph_start > line.glyph_end {
            continue;
        }
        let end = line.glyph_end.min(glyphs.len() - 1);
        let mut shift = 0.0f32;
        for i in line.glyph_start..=end {
            if i > line.glyph_start {
                let (prev, cur) = (&glyphs[i - 1], &glyphs[i]);
                if prev.font_index == cur.font_index
                    && prev.key.px == cur.key.px
                    && let Some(font) = fonts.get(cur.font_index)
                {
                    let table = gpos.get(cur.font_index).and_then(|g| g.as_ref());
                    if let Some(k) =
                        font.kern_any_indexed(table, prev.key.glyph_index, cur.key.glyph_index, cur.key.px)
                    {
                        shift += k;
                    }
                }
            }
            glyphs[i].x += shift;
        }
    }
    glyphs
}
