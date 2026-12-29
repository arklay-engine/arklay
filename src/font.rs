//! The shared text font: metrics, glyph decoding and tinted drawing.
//!
//! One encoded byte stream is decoded left to right into [`Glyph`]s. Plain
//! bytes address the glyph grid directly, `0xF8`/`0xF9`/`0xFA` select the
//! extended glyph pages with a second byte, and a few control bytes move or
//! stop the cursor. [`Font::draw_text`] samples the sheet through the
//! original's CLUT-driven [`Tint`] table and the pending 2D sprite path.
//!
//! Two byte spaces share the grid. The game-text encoding — what
//! [`crate::charset`] produces, and what the RDT and message data already
//! hold — is what [`Glyphs::new`] decodes: every plain byte draws its own
//! cell. [`Glyphs::text_8x14`] is the original's `PrintText8x14`
//! (0x00455520) ASCII-buffer renderer, whose 40/41 are `(` and `)` and are
//! remapped to the sheet's round parentheses; see its own note.

use std::sync::Arc;

use crate::hires::Replacement;
use crate::model::{PALETTE_ROW_LEN, Texture8};
use crate::pack::{AssetClass, Pack};
use crate::render::{Framebuffer, SpriteDraw};

pub use crate::render::Tint;

pub mod xml;

pub use xml::FontDef;

/// Glyph height in pixels for both sheet widths.
pub const GLYPH_HEIGHT: i32 = 14;
/// Width at which an install's sheet is the 768-wide Japanese one rather than
/// a 256-wide Western `fontus.tim`.
pub const JPN_SHEET_WIDTH: u32 = 768;

/// Classic REbirth's Western sheet, which every pack carries: font `00`.
pub const WESTERN_ID: u8 = 0x00;
/// The Japanese sheet, packed when the install ships one: font `01`.
pub const JAPANESE_ID: u8 = 0x01;
/// Classic REbirth's Western sheet (its `DATA/PBFONT0.TIM`) as the indexed
/// BMP every pack carries as font [`WESTERN_ID`]: the Japanese sheet's 14px
/// cells with the kana replaced by accented Latin, drawn at CR's proportional
/// advances ([`xml::WESTERN`]). HD packs made for CR replace this sheet, not
/// the releases' `fontus.tim`.
pub const WESTERN_SHEET: &[u8] = include_bytes!("../games/re1/font/00.bmp");

/// The pack's font ids, ascending: every `font/<id>.xml` entry.
pub fn ids(pack: &Pack) -> Vec<u8> {
    let mut ids: Vec<u8> = pack
        .paths()
        .filter(|path| path.to_ascii_lowercase().ends_with(".xml"))
        .filter_map(xml::entry_id)
        .collect();
    ids.sort_unstable();
    ids.dedup();
    ids
}

/// Read and parse font `id`'s description, warning and returning `None` when
/// it is missing or invalid.
pub fn read_def(pack: &Pack, id: u8) -> Option<FontDef> {
    let entry = xml::entry(id);
    let text = pack.read(&entry).ok()?;
    let parsed = std::str::from_utf8(&text)
        .map_err(anyhow::Error::from)
        .and_then(FontDef::parse);
    match parsed {
        Ok(def) => Some(def),
        Err(err) => {
            crate::warning!("warning: invalid {entry}: {err:#}");
            None
        }
    }
}

/// The font a session in `script` draws with: the lowest id whose sheet and
/// description are both packed and declare `script`, else the lowest usable
/// id of any script.
pub fn session_font(pack: &Pack, script: crate::charset::Script) -> Option<(u8, FontDef)> {
    let usable: Vec<(u8, FontDef)> = ids(pack)
        .into_iter()
        .filter(|&id| pack.has_asset(&xml::stem(id), AssetClass::Image))
        .filter_map(|id| Some((id, read_def(pack, id)?)))
        .collect();
    let index = usable
        .iter()
        .position(|(_, def)| def.script == script)
        .unwrap_or(0);
    usable.into_iter().nth(index)
}

/// Decode the sheet a session in `script` draws with, or `None` when the pack
/// carries no usable font.
pub fn load_session(pack: &Pack, script: crate::charset::Script) -> Option<Font> {
    let (id, def) = session_font(pack, script)?;
    load_with(pack, id, def)
}

/// Decode font `id`, or `None` when the pack carries no usable sheet and
/// description for it.
///
/// The sheet is looked up by stem, so a mod may replace it with any image
/// format, and a mod may add fonts of its own.
pub fn load(pack: &Pack, id: u8) -> Option<Font> {
    load_with(pack, id, read_def(pack, id)?)
}

fn load_with(pack: &Pack, id: u8, def: FontDef) -> Option<Font> {
    let stem = xml::stem(id);
    let asset = pack.read_asset(&stem, AssetClass::Image).ok().flatten()?;
    match crate::assets::decode_texture(&asset, crate::assets::Geometry::Shipped) {
        Ok(texture) => {
            let mut font = Font::new(texture, def);
            if !pack.hires().is_empty() {
                let candidates = crate::hires::font_candidates(&font.texture);
                font.hd =
                    crate::hires::replacement(pack, &candidates, || format!("{stem} glyph page"))
                        .map(HdGlyphs::new);
            }
            Some(font)
        }
        Err(err) => {
            crate::warning!("warning: invalid {}: {err:#}", asset.path());
            None
        }
    }
}

/// Classic REbirth's Western sheet as the engine draws it: the shipped
/// [`WESTERN_SHEET`] with its [`xml::WESTERN`] description.
pub fn western() -> Font {
    let texture = crate::bmp::decode_indexed_page(WESTERN_SHEET)
        .expect("the shipped Western sheet is an indexed BMP");
    Font::new(texture, FontDef::western())
}

/// A font sheet's sheet-wide metrics, read from its `font/<id>.xml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FontMetrics {
    /// Default glyph advance: 14 for the Japanese sheet, 8 for the Western
    /// sheet (the original's `fontus.tim` pitch, which Classic REbirth's
    /// sheet keeps as its default advance).
    pub glyph_w: i32,
    /// The sheet's cell pitch: 14 on both sheets. Classic REbirth's Western
    /// sheet lays its glyphs out in the Japanese sheet's cells.
    pub cell_w: i32,
    /// Left margin of a message box.
    pub left_margin: i32,
    /// Room-message y.
    pub text_y: i32,
    /// Menu and item-name/description y.
    pub menu_y: i32,
    /// Where a yes/no question draws its choice, when the font says
    /// (RE2's); otherwise the message window's RE1 places.
    pub choice: Option<ChoiceLayout>,
}

/// A yes/no question's choice drawn on the question's last line, as RE2
/// draws it: the labels at their own x, each cursor a fixed offset left of
/// its label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChoiceLayout {
    /// The x of `Yes`.
    pub yes_x: i32,
    /// The x of `No`.
    pub no_x: i32,
    /// The cursor cell's x less its label's.
    pub cursor_dx: i32,
}

/// One glyph cell's tight metrics: its left trim and advance.
///
/// A cell drawn under the tight path blits at `x - indent` and advances the
/// cursor by `advance`, as Classic REbirth's text renderer does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlyphMetric {
    /// Pixels the cell is shifted left when drawn.
    pub indent: i32,
    /// Horizontal cursor advance after the cell.
    pub advance: i32,
}

impl GlyphMetric {
    /// The full-cell metric: no trim, one cell of advance.
    const fn full(glyph_w: i32) -> Self {
        Self {
            indent: 0,
            advance: glyph_w,
        }
    }
}

/// The plain-glyph grid's columns (18 cells per page).
const PAGE_COLUMNS: usize = 18;
/// The x offset of the second (right) glyph page.
const RIGHT_PAGE_X: i32 = 256;

/// One font sheet's per-cell metrics: Classic REbirth's advance and indent
/// for each glyph cell.
///
/// The table covers the two glyph pages [`Glyphs`] decodes: the plain/`0xF8`
/// left page at x 0 and the `0xF9`/`0xFA` right page at x 256. Every cell
/// defaults to the full-cell [`GlyphMetric`] of the default advance; the
/// font's `<glyph>` entries replace the cells CR's own width tables list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlyphTable {
    glyph_w: i32,
    pages: [Vec<GlyphMetric>; 2],
}

impl GlyphTable {
    /// The table `def` describes for `texture`: `rows` full cells per page
    /// with the description's glyph entries applied to the left page. An
    /// entry's cell is the left grid's index: a plain byte, or `0xEA + nn`
    /// for `0xF8 nn`.
    pub fn new(texture: &Texture8, def: &FontDef) -> Self {
        let rows = (texture.height as i32 / GLYPH_HEIGHT).max(0) as usize;
        let full = GlyphMetric::full(def.metrics.glyph_w);
        let mut table = Self {
            glyph_w: def.metrics.glyph_w,
            pages: [
                vec![full; rows * PAGE_COLUMNS],
                vec![full; rows * PAGE_COLUMNS],
            ],
        };
        for &(cell, metric) in &def.glyphs {
            table.set(0, 2 + cell / PAGE_COLUMNS, cell % PAGE_COLUMNS, metric);
        }
        table
    }

    /// The metric of the cell at `(page, row, col)`, falling back to the full
    /// cell for out-of-range cells.
    pub fn get(&self, page: usize, row: usize, col: usize) -> GlyphMetric {
        self.pages
            .get(page)
            .and_then(|cells| cells.get(row * PAGE_COLUMNS + col))
            .copied()
            .unwrap_or_else(|| GlyphMetric::full(self.glyph_w))
    }

    /// The metric of the cell at sheet texel `(u, v)`, the coordinate pair
    /// [`Glyph`] carries.
    fn at(&self, u: i32, v: i32, glyph_w: i32) -> GlyphMetric {
        let glyph_w = glyph_w.max(1);
        // The third page (the stage-five kanji rows) has no table entries
        // and takes the full cell, like the kanji page.
        let page = (u / RIGHT_PAGE_X).max(0) as usize;
        let col = ((u - page as i32 * RIGHT_PAGE_X) / glyph_w).max(0) as usize;
        let row = (v / GLYPH_HEIGHT).max(0) as usize;
        self.get(page, row, col)
    }

    fn set(&mut self, page: usize, row: usize, col: usize, metric: GlyphMetric) {
        if let Some(cells) = self.pages.get_mut(page)
            && let Some(cell) = cells.get_mut(row * PAGE_COLUMNS + col)
        {
            *cell = metric;
        }
    }
}

/// One decoded step of an encoded text stream.
///
/// Cursor-only steps (spaces, `0xFF` half-advances) and no-ops have a zero
/// size; [`Glyph::visible`] distinguishes them from drawable glyphs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyph {
    /// Top-left texel of the glyph in the sheet.
    pub u: i32,
    pub v: i32,
    /// Drawable size; zero for a cursor-only step.
    pub width: i32,
    pub height: i32,
    /// Horizontal cursor advance after the step.
    pub advance: i32,
    /// Whether this is the reserved missing-glyph cell; the font draws these
    /// from its synthetic box rather than from the sheet.
    pub missing: bool,
    /// Pixels the cell is shifted left when drawn (the tight path's trim).
    pub indent: i32,
}

impl Glyph {
    /// A cursor-only step that draws nothing.
    fn cursor(advance: i32) -> Self {
        Self {
            u: 0,
            v: 0,
            width: 0,
            height: 0,
            advance,
            missing: false,
            indent: 0,
        }
    }

    /// Whether this step draws a glyph.
    pub fn visible(self) -> bool {
        self.width > 0 && self.height > 0
    }
}

/// Which glyph grid a byte stream addresses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlyphGrid {
    /// The game's encoded grid: a plain byte lands on row `byte / 18`, whose
    /// texture rows start at `v = 28` on both sheets. The original's
    /// `PrintFormattedText` (0x00455190) adds those two rows.
    Encoded,
    /// The original's `PrintText8x14` (0x00455520) grid: a plain byte
    /// addresses the grid directly with **no** two-row bias, `' '` advances
    /// without a glyph and `0x00` ends the string. The item box's empty-slot
    /// label and the countdown timer come through this renderer, which is why
    /// `_Nothing_` lands on the Latin cells of the Japanese sheet.
    Text8x14,
}

/// Iterator over the glyphs of one encoded byte stream.
///
/// `0x00` advances one cell, `0xFF` half a cell, `0xFB` is a no-op, and
/// `0x01`/`0x07` end the stream. A truncated `0xF8`/`0xF9`/`0xFA` sequence
/// also ends it without a glyph.
///
/// Every plain byte draws its own grid cell, whatever the sheet holds there.
/// The original's game-text renderers all index the grid in this same
/// unredirected way — the message pass (`message_render_chars`, 0x00456020),
/// `PrintFormattedText` (0x00455190) and the item-name drawer (0x00454fd0) —
/// so no byte of the game-text encoding is ever spent on a second meaning.
/// The `0x28`/`0x29` cells are the letters L and M on the shipped sheet; see
/// [`Glyphs::text_8x14`] for the one renderer that works in ASCII instead.
pub struct Glyphs<'a> {
    bytes: &'a [u8],
    position: usize,
    metrics: FontMetrics,
    table: Option<&'a GlyphTable>,
    /// Only the ASCII `PrintText8x14` grid sets this; see
    /// [`Glyphs::text_8x14`].
    remap_parentheses: bool,
    grid: GlyphGrid,
}

impl<'a> Glyphs<'a> {
    /// Decode game-text `bytes` with `metrics`: every plain byte samples its
    /// own left-page cell, so `0x28`/`0x29` are the letters L and M.
    ///
    /// The round parentheses are the `0xF8 0x16`/`0xF8 0x17` cells the charset
    /// encodes them to, and a stream that spells `(` with `0xF8 0x16` samples
    /// the same cell as [`Glyphs::text_8x14`]'s parenthesis remap.
    pub fn new(bytes: &'a [u8], metrics: FontMetrics) -> Self {
        Self {
            bytes,
            position: 0,
            metrics,
            table: None,
            remap_parentheses: false,
            grid: GlyphGrid::Encoded,
        }
    }

    /// Decode one byte stream with the original's `PrintText8x14`
    /// (0x00455520) grid: the plain bytes are *ASCII*, each addressing the
    /// sheet at `v = (b/18)*14` with no `+2` row bias, and 40/41 — ASCII `(`
    /// and `)` — are remapped to the sheet's round parentheses at
    /// `(56, 224)`/`(70, 224)`.
    ///
    /// The missing bias is what makes this a separate byte space: its row
    /// `b/18` is the game-text grid's row `b/18 - 2` (the grid [`Glyphs::new`]
    /// decodes starts two rows in at `v = 28`), so its `L` is byte 76 and
    /// lands on the same cell the game-text encoding spells `0x28`. The remap
    /// is a consequence of that space, not of the sheet: an ASCII `(` would
    /// otherwise sample cell 40, a controller symbol, and the letter the byte
    /// looks like is 76 instead — so it can never hide a letter. The game-text
    /// encoding spells the same parenthesis `0xF8 0x16`, which [`Glyphs::new`]
    /// samples directly.
    pub fn text_8x14(bytes: &'a [u8], metrics: FontMetrics) -> Self {
        Self {
            bytes,
            position: 0,
            metrics,
            table: None,
            remap_parentheses: true,
            grid: GlyphGrid::Text8x14,
        }
    }

    /// Use `table`'s per-glyph metrics instead of the full-cell default, the
    /// Latin tight path.
    pub fn tight(mut self, table: &'a GlyphTable) -> Self {
        self.table = Some(table);
        self
    }

    /// The metric of the glyph cell at `(u, v)`: the tight table's entry when
    /// one is selected, else the full cell.
    fn metric(&self, u: i32, v: i32) -> GlyphMetric {
        match self.table {
            Some(table) => table.at(u, v, self.metrics.cell_w),
            None => GlyphMetric::full(self.metrics.glyph_w),
        }
    }

    fn glyph(&self, u: i32, v: i32) -> Glyph {
        let metric = self.metric(u, v);
        Glyph {
            u,
            v,
            width: self.metrics.cell_w,
            height: GLYPH_HEIGHT,
            advance: metric.advance,
            missing: false,
            indent: metric.indent,
        }
    }

    /// The reserved missing-glyph cell: the synthetic box carries no sheet
    /// coordinate, so it samples from `u = v = 0` of the box texture and keeps
    /// the full-cell metric (the box is a full cell wide).
    fn missing_glyph(&self) -> Glyph {
        Glyph {
            u: 0,
            v: 0,
            width: self.metrics.glyph_w,
            height: GLYPH_HEIGHT,
            advance: self.metrics.glyph_w,
            missing: true,
            indent: 0,
        }
    }
}

impl Iterator for Glyphs<'_> {
    type Item = Glyph;

    fn next(&mut self) -> Option<Glyph> {
        // `PrintText8x14` has no escapes: every byte below `0x0C` is an ASCII
        // control or a space and never reaches the grid.
        if self.grid == GlyphGrid::Text8x14 {
            let byte = *self.bytes.get(self.position)?;
            self.position += 1;
            if byte == 0 {
                return None;
            }
            if byte == b' ' {
                return Some(Glyph::cursor(self.metrics.glyph_w));
            }
            return Some(self.plain_glyph(byte));
        }
        loop {
            let byte = *self.bytes.get(self.position)?;
            match byte {
                0x01 | 0x07 => return None,
                0x00 => {
                    self.position += 1;
                    // The space cell is the plain grid's first cell.
                    return Some(Glyph::cursor(self.metric(0, 28).advance));
                }
                0xFB => self.position += 1,
                0xFF => {
                    self.position += 1;
                    return Some(Glyph::cursor(self.metrics.glyph_w / 2));
                }
                0xF8..=0xFA => {
                    let parameter = i32::from(*self.bytes.get(self.position + 1)?);
                    self.position += 2;
                    // The reserved missing-glyph pair draws the synthetic
                    // box, not a sheet cell; see `charset::MISSING`.
                    if [byte, parameter as u8] == crate::charset::MISSING {
                        return Some(self.missing_glyph());
                    }
                    // `0xFA` operands from `STAGE_FIVE_OPERAND` address the
                    // stage-five kanji rows on the sheet's third page.
                    let five = i32::from(crate::charset::STAGE_FIVE_OPERAND);
                    let (kanji_page, parameter) = if byte == 0xFA && parameter >= five {
                        (512, parameter - five)
                    } else {
                        (256, parameter)
                    };
                    let col = parameter % 18;
                    let row = parameter / 18;
                    let (page, v) = match byte {
                        0xF8 => (0, (row + 15) * GLYPH_HEIGHT),
                        0xF9 => (256, row * GLYPH_HEIGHT),
                        _ => (kanji_page, (row + 14) * GLYPH_HEIGHT),
                    };
                    let mut glyph = self.glyph(page + col * self.metrics.cell_w, v);
                    // Classic REbirth's text draw (DLL 0x10069600) skips the
                    // indent shift for an `0xF8` cell but still advances past
                    // it, so the cell draws at the cursor and moves it by
                    // `indent + width`.
                    if byte == 0xF8 && self.table.is_some() {
                        glyph.advance += glyph.indent;
                        glyph.indent = 0;
                    }
                    return Some(glyph);
                }
                _ => {
                    self.position += 1;
                    return Some(self.plain_glyph(byte));
                }
            }
        }
    }
}

impl Glyphs<'_> {
    /// One plain byte of the sheet's glyph grid, with the grid's row bias and
    /// the ASCII path's parenthesis remap applied.
    fn plain_glyph(&self, byte: u8) -> Glyph {
        // The original's `PrintText8x14` — which reads an ASCII buffer, not
        // the game-text encoding — draws ASCII '(' and ')' as the sheet's
        // round parentheses. Only the ASCII grid sets the flag.
        // The Western sheet keeps them in the plain grid's 0x05/0x06 cells.
        if self.remap_parentheses {
            let western = self.metrics.glyph_w < self.metrics.cell_w;
            let cells = if western {
                [(5 * self.metrics.cell_w, 28), (6 * self.metrics.cell_w, 28)]
            } else {
                [(56, 224), (70, 224)]
            };
            if byte == 0x28 {
                return self.glyph(cells[0].0, cells[0].1);
            }
            if byte == 0x29 {
                return self.glyph(cells[1].0, cells[1].1);
            }
        }
        let byte = i32::from(byte);
        let col = byte % 18;
        let row = byte / 18;
        let bias = if self.grid == GlyphGrid::Encoded {
            28
        } else {
            0
        };
        self.glyph(col * self.metrics.cell_w, bias + row * GLYPH_HEIGHT)
    }
}

/// Give `texture` a palette row for each text colour row after its first:
/// the first row under the row's multiplier, each channel's product over
/// 255 rounded as RE2's PC version rounds a sprite's, or the first row
/// again where the row has none.
fn tint_rows(texture: &mut Texture8, tints: &[Option<[u8; 3]>; xml::TINT_ROWS]) {
    let first: Vec<([u8; 4], bool)> = (0..=u8::MAX)
        .map(|index| (texture.palette(0, index), texture.palette_stp(0, index)))
        .collect();
    texture.palettes.resize(PALETTE_ROW_LEN, [0; 4]);
    texture.stp.resize(PALETTE_ROW_LEN, false);
    for tint in &tints[1..] {
        for &([r, g, b, a], stp) in &first {
            let [r, g, b] = match tint {
                Some(by) => [(r, by[0]), (g, by[1]), (b, by[2])]
                    .map(|(channel, by)| ((u32::from(channel) * u32::from(by) + 127) / 255) as u8),
                None => [r, g, b],
            };
            texture.palettes.push([r, g, b, a]);
            texture.stp.push(stp);
        }
    }
}

/// A loaded font sheet with the script and metrics its description declares.
#[derive(Debug, Clone)]
pub struct Font {
    pub texture: Texture8,
    pub metrics: FontMetrics,
    /// The byte space the sheet's cells are encoded in.
    script: crate::charset::Script,
    /// The synthetic hollow box the reserved missing-glyph cell draws; see
    /// [`crate::charset::MISSING`]. Kept out of `texture` so the decoded sheet
    /// is never mutated.
    missing: Texture8,
    /// The sheet's tight per-glyph metrics: Classic REbirth's width table.
    pub glyph_table: GlyphTable,
    /// The HD replacement of the sheet's glyph page, when the pack has one.
    pub hd: Option<HdGlyphs>,
    /// The multiplier of each text colour row the description tints
    /// ([`FontDef::tints`]): twice the primitive's colour, capped. The
    /// sheet's palette row of the same number holds its first row under it.
    tints: [Option<[u8; 3]>; xml::TINT_ROWS],
}

impl Font {
    /// Pair `texture` with the script and metrics `def` describes.
    ///
    /// The decoded sheet's texels and first palette row are left
    /// byte-identical; the missing-glyph placeholder is a separate synthetic
    /// texture, so no sheet cell is ever clobbered. A description with
    /// tints gets a palette row for each text colour row after the first.
    pub fn new(mut texture: Texture8, def: FontDef) -> Self {
        let glyph_table = GlyphTable::new(&texture, &def);
        let tints = def
            .tints
            .map(|tint| tint.map(|colour| colour.map(|channel| channel.saturating_mul(2))));
        if tints.iter().any(Option::is_some) {
            tint_rows(&mut texture, &tints);
        }
        // The box has the sheet's palette, its tinted rows too.
        let missing = missing_box_texture(&texture, def.metrics.glyph_w);
        Self {
            texture,
            metrics: def.metrics,
            script: def.script,
            missing,
            glyph_table,
            hd: None,
            tints,
        }
    }

    /// Whether the description gives text colour row `row` a colour of its
    /// own ([`FontDef::tints`]).
    pub fn tints_row(&self, row: i32) -> bool {
        usize::try_from(row).is_ok_and(|row| self.tints.get(row).is_some_and(Option::is_some))
    }

    /// How `tint`'s text draws: the sheet's palette row, the tint over it,
    /// and the whole as a colour multiplier (an HD page's). The named tints
    /// are the text's colour rows ([`Tint::from_clut_row`]), and one the
    /// description tints is drawn from its own palette row, where the
    /// product is rounded as the original's is. A colour of the caller's own
    /// ([`Tint::Rgb`]) is always the engine's multiplier over the sheet.
    fn tinted(&self, tint: Tint) -> (usize, Tint, [u8; 3]) {
        let row = match tint {
            Tint::White | Tint::Rgb(..) => None,
            Tint::Green => Some(1),
            Tint::Red => Some(2),
            Tint::Grey => Some(3),
            Tint::Yellow => Some(4),
        };
        match row.and_then(|row| Some((row, self.tints[row]?))) {
            Some((row, by)) => (row, Tint::White, by),
            None => (0, tint, tint.rgb()),
        }
    }

    /// The script the font's description declares. Every stream the session
    /// draws must be encoded in this script's byte space.
    pub fn script(&self) -> crate::charset::Script {
        self.script
    }

    /// The decoded glyph stream of game-text `bytes`, with the tight table
    /// when `tight`.
    fn glyphs<'a>(&'a self, tight: bool, bytes: &'a [u8]) -> Glyphs<'a> {
        let glyphs = Glyphs::new(bytes, self.metrics);
        // Both tables are Classic REbirth's. The Japanese sheet draws its
        // full 14px cells unless asked for them, as the original does; the
        // Western sheet always draws at CR's proportional advances.
        if tight || self.script() == crate::charset::Script::Latin {
            glyphs.tight(&self.glyph_table)
        } else {
            glyphs
        }
    }

    /// The total horizontal advance of `bytes` drawn by [`Font::draw_text`]
    /// under `tight` metrics.
    pub fn advance(&self, tight: bool, bytes: &[u8]) -> i32 {
        self.glyphs(tight, bytes).map(|glyph| glyph.advance).sum()
    }

    /// The first glyph's indent under `tight` metrics: how far left of the
    /// cursor [`Font::draw_text`] blits its cell (0 for an empty `bytes`).
    pub fn indent(&self, tight: bool, bytes: &[u8]) -> i32 {
        self.glyphs(tight, bytes)
            .next()
            .map_or(0, |glyph| glyph.indent)
    }

    /// The width Classic REbirth's own measure (DLL `0x10069440`) gives
    /// `bytes`: the width CR centres a line by. It reads the same table as
    /// the tight path but differs from the drawn [`Font::advance`] in two
    /// ways: an `0xF8` cell counts its width without its indent, and a
    /// right-page cell (`0xF9`/`0xFA nn`) counts a full cell and then reads
    /// its operand `nn` again as a code of its own.
    pub fn classic_rebirth_width(&self, bytes: &[u8]) -> i32 {
        // CR's table is indexed by the left grid's cell: a plain byte, or
        // `0xEA + nn` for `0xF8 nn`.
        let width = |cell: usize| {
            self.glyph_table
                .get(0, 2 + cell / PAGE_COLUMNS, cell % PAGE_COLUMNS)
                .advance
        };
        let mut total = 0;
        let mut position = 0;
        while let Some(&byte) = bytes.get(position) {
            match byte {
                0x01 | 0x07 => break,
                // A colour code and its operand.
                0x05 => position += 2,
                0xF8 => {
                    if let Some(&operand) = bytes.get(position + 1) {
                        total += width(0xEA + usize::from(operand));
                    }
                    position += 2;
                }
                0xF9 | 0xFA => {
                    total += self.metrics.cell_w;
                    position += 1;
                }
                0xFB => position += 1,
                _ => {
                    total += width(usize::from(byte));
                    position += 1;
                }
            }
        }
        total
    }

    /// The advance of the single encoded step at `bytes[0]` (with its operand
    /// for an extended page) under `tight`, on [`Font::draw_text`]'s path.
    ///
    /// Used by the pixel-budget wrapping and clipping, which mirror
    /// [`Font::draw_text`].
    pub fn step_advance(&self, tight: bool, bytes: &[u8]) -> i32 {
        match bytes.first() {
            None | Some(0x01 | 0x07 | 0xFB) => 0,
            Some(&byte) => {
                let len = if (0xF8..=0xFA).contains(&byte) { 2 } else { 1 };
                self.glyphs(tight, &bytes[..len.min(bytes.len())])
                    .map(|glyph| glyph.advance)
                    .sum()
            }
        }
    }

    /// Draw a game-text stream left to right from `(x, y)`.
    ///
    /// Every step advances the cursor by its own advance; glyphs sample
    /// palette row 0 (the sheet's grey ramp) mixed by `tint`, or the palette
    /// row of a colour row the font tints ([`Font::tints_row`]), and scaled by
    /// `brightness`. Under `tight` the sheet's per-glyph metrics trim each
    /// cell and use its own advance (the Latin path); otherwise every glyph
    /// fills its cell (the Japanese default). No byte is redirected: see
    /// [`Glyphs::new`].
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &self,
        framebuffer: &mut Framebuffer,
        x: i32,
        y: i32,
        tint: Tint,
        brightness: u8,
        bytes: &[u8],
        tight: bool,
    ) {
        self.draw_glyphs(framebuffer, x, y, tint, brightness, bytes, tight, None);
    }

    /// [`Font::draw_text`], condensed horizontally when the stream's advance
    /// is wider than `max_width`.
    ///
    /// A window sized for the original's own text overflows when a pack
    /// draws Latin through the Japanese sheet's wider letters. Over budget,
    /// every glyph's position and width scale by `max_width / advance`
    /// (nearest sampling), so the whole line stays inside the window; text
    /// that already fits draws exactly as [`Font::draw_text`] does.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_fit(
        &self,
        framebuffer: &mut Framebuffer,
        x: i32,
        y: i32,
        tint: Tint,
        brightness: u8,
        bytes: &[u8],
        tight: bool,
        max_width: i32,
    ) {
        let advance = self.advance(tight, bytes);
        let fit = (max_width > 0 && advance > max_width).then_some((max_width, advance));
        self.draw_glyphs(framebuffer, x, y, tint, brightness, bytes, tight, fit);
    }

    /// Draw a plain byte string with the original's `PrintText8x14`
    /// (0x00455520) glyph grid; see [`Glyphs::text_8x14`].
    ///
    /// The renderer is the same as [`Font::draw_text`]'s, minus the encoded
    /// grid's two-row bias (the original's `PrintText8x14(.., flags = 0)`).
    pub fn draw_text_8x14(
        &self,
        framebuffer: &mut Framebuffer,
        x: i32,
        y: i32,
        tint: Tint,
        bytes: &[u8],
    ) {
        let mut sprites: Vec<SpriteDraw<'_>> = Vec::new();
        let mut cursor = x;
        for glyph in Glyphs::text_8x14(bytes, self.metrics) {
            if glyph.visible() {
                let dst = [cursor, y, glyph.width, glyph.height];
                self.queue_glyph(framebuffer, &mut sprites, glyph, dst, 0, tint);
            }
            cursor += glyph.advance;
        }
        framebuffer.draw_sprites(&mut sprites);
    }

    /// The x the self-destruct clock draws at: the original places the same
    /// string for each sheet's pitch (`Biohazard.exe` pushes `0x68` for its
    /// 14-pixel cells, the USA build `0x84` for its 8-pixel ones).
    pub fn countdown_x(&self) -> i32 {
        if self.metrics.glyph_w == 14 {
            0x68
        } else {
            0x84
        }
    }

    /// The byte RE 2's self-destruct clock draws its seconds' mark with: the
    /// converted sheet's cell for the straight quote, or the Western sheet's
    /// own quote in a font with nothing there or, in Japanese, a kana.
    pub fn clock_quote(&self) -> u8 {
        const OWN: u8 = crate::convert_re2::STRAIGHT_QUOTE;
        let inked = |glyph: Glyph| {
            let texel = |(x, y): (i32, i32)| {
                let at = y as usize * self.texture.width as usize + x as usize;
                self.texture.indices.get(at).is_some_and(|&ink| ink != 0)
            };
            (glyph.v..glyph.v + glyph.height)
                .flat_map(|y| (glyph.u..glyph.u + glyph.width).map(move |x| (x, y)))
                .any(texel)
        };
        if self.script == crate::charset::Script::Latin
            && self.glyphs(true, &[OWN]).next().is_some_and(inked)
        {
            OWN
        } else {
            0x19
        }
    }

    /// Queue one visible glyph drawn into `dst`, or draw it at once as an HD
    /// quad when the frame captures replacements and the sheet's HD page
    /// covers the cell. The replaced draw punches the HD glyph's own
    /// coverage, so the HD page's letter shapes show whole even where they
    /// differ from the sheet's.
    fn queue_glyph<'a>(
        &'a self,
        framebuffer: &mut Framebuffer,
        sprites: &mut Vec<SpriteDraw<'a>>,
        glyph: Glyph,
        dst: [i32; 4],
        brightness: u8,
        tint: Tint,
    ) {
        let src = [glyph.u, glyph.v, glyph.width, glyph.height];
        let (row, over, [r, g, b]) = self.tinted(tint);
        if glyph.missing {
            sprites.push(SpriteDraw::indexed(
                &self.missing,
                src,
                dst,
                row,
                brightness,
                over,
            ));
            return;
        }
        let hd = self.hd.as_ref().filter(|hd| {
            framebuffer.records() && hd.covers(src, self.metrics.glyph_w, self.script())
        });
        let Some(hd) = hd else {
            sprites.push(SpriteDraw::indexed(
                &self.texture,
                src,
                dst,
                row,
                brightness,
                over,
            ));
            return;
        };
        let [fw, fh] = hd.art.frame.map(|v| v as f32);
        let [sx, sy, sw, sh] = src.map(|v| v as f32);
        let [dx, dy, dw, dh] = dst.map(|v| v as f32);
        let uv = [sx / fw, sy / fh, (sx + sw) / fw, (sy + sh) / fh];
        let scale = f32::from(crate::render::brightness_scale(brightness)) / 255.0;
        let colour = [r, g, b].map(|channel| f32::from(channel) / 255.0 * scale);
        framebuffer.draw_replaced(
            hd.art.clone(),
            [dx, dy, dx + dw, dy + dh],
            uv,
            colour,
            |framebuffer| {
                framebuffer.draw_sprites(&mut [SpriteDraw::indexed(
                    &hd.coverage,
                    src,
                    dst,
                    0,
                    brightness,
                    tint,
                )]);
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_glyphs(
        &self,
        framebuffer: &mut Framebuffer,
        x: i32,
        y: i32,
        tint: Tint,
        brightness: u8,
        bytes: &[u8],
        tight: bool,
        fit: Option<(i32, i32)>,
    ) {
        let glyphs = self.glyphs(tight, bytes);
        // Offsets from `x` scale by `fit` = (budget, advance); a glyph's
        // width is the gap between its scaled edges so neighbours still abut.
        let scale = |offset: i32| match fit {
            Some((budget, advance)) => (offset * budget).div_euclid(advance),
            None => offset,
        };
        // Every glyph is one tinted sprite at the pending-sprite depth the
        // brightness selects. The original's text renderers all leave the
        // descriptor's colour multipliers at 0x80, so `AddTintSprite` never
        // takes its zero-tint shadow branch and no drop shadow is drawn.
        let mut sprites: Vec<SpriteDraw<'_>> = Vec::new();
        let mut cursor = x;
        for glyph in glyphs {
            if glyph.visible() {
                // The tight path trims the cell's left bearing.
                let offset = cursor - x - glyph.indent;
                let left = x + scale(offset);
                let width = if fit.is_some() {
                    (x + scale(offset + glyph.width) - left).max(1)
                } else {
                    glyph.width
                };
                let dst = [left, y, width, glyph.height];
                self.queue_glyph(framebuffer, &mut sprites, glyph, dst, brightness, tint);
            }
            cursor += glyph.advance;
        }
        framebuffer.draw_sprites(&mut sprites);
    }
}

/// A font sheet's HD glyph page and the source-resolution mask a replaced
/// glyph punches.
#[derive(Debug, Clone)]
pub struct HdGlyphs {
    /// The HD image of the sheet's left 256 x 256 page.
    pub art: Arc<Replacement>,
    /// Index 1 wherever any HD texel over the source texel shows, so the
    /// overlay keeps the HD letter's whole shape rather than the sheet's.
    coverage: Texture8,
}

/// The Japanese sheet's hiragana block, `[row, first column]` ranges of the
/// left page: rows 7 to 10 and the first three cells of row 11. Classic
/// REbirth's Western page, which HD packs replace, holds accented Latin
/// there, so those cells keep drawing from the sheet.
const HIRAGANA_ROWS: std::ops::RangeInclusive<i32> = 7..=10;
const HIRAGANA_TAIL: (i32, i32) = (11, 3);

impl HdGlyphs {
    pub fn new(art: Arc<Replacement>) -> Self {
        let [width, height] = art.frame;
        let image = &art.image;
        let mut indices = vec![0u8; (width * height) as usize];
        for y in 0..height {
            let rows = (y * image.height / height)..((y + 1) * image.height / height);
            for x in 0..width {
                let columns = (x * image.width / width)..((x + 1) * image.width / width);
                let shows = rows.clone().any(|row| {
                    columns.clone().any(|column| {
                        let offset = (row * image.width + column) as usize * 4 + 3;
                        image.rgba.get(offset).is_some_and(|&alpha| alpha > 0)
                    })
                });
                if shows {
                    indices[(y * width + x) as usize] = 1;
                }
            }
        }
        let mut palettes = vec![[0u8; 4]; PALETTE_ROW_LEN];
        palettes[1] = [255; 4];
        Self {
            art,
            coverage: Texture8 {
                width,
                height,
                indices,
                palettes,
                stp: Vec::new(),
            },
        }
    }

    /// Whether the sheet cell `src` (`[u, v, w, h]`), on a sheet of
    /// `glyph_w`-wide cells, draws from the HD page.
    fn covers(&self, src: [i32; 4], glyph_w: i32, script: crate::charset::Script) -> bool {
        let [u, v, w, h] = src;
        let [width, height] = self.art.frame.map(|v| v as i32);
        if u < 0 || v < 0 || u + w > width || v + h > height {
            return false;
        }
        if script == crate::charset::Script::Japanese {
            let (row, column) = (v / GLYPH_HEIGHT, u / glyph_w.max(1));
            let (tail_row, tail_columns) = HIRAGANA_TAIL;
            if HIRAGANA_ROWS.contains(&row) || (row == tail_row && column < tail_columns) {
                return false;
            }
        }
        true
    }
}

/// Build the synthetic hollow box the reserved missing-glyph cell draws.
///
/// It is one glyph cell wide and [`GLYPH_HEIGHT`] tall; the strokes use the
/// palette index the shipped glyph pixels do, and the palettes are cloned from
/// the sheet, so the box takes the same tint and brightness as the text around
/// it. The sheet itself is untouched.
fn missing_box_texture(texture: &Texture8, glyph_w: i32) -> Texture8 {
    /// The palette index the shipped glyph strokes use (a dark grey that the
    /// tint pass maps to the text colour).
    const INK: u8 = 8;
    let width = glyph_w.max(1) as u32;
    let height = GLYPH_HEIGHT as u32;
    let mut indices = vec![0u8; (width * height) as usize];
    for y in 0..height {
        for x in 0..width {
            let edge = y == 0 || y == height - 1 || x == 0 || x == width - 1;
            indices[(y * width + x) as usize] = if edge { INK } else { 0 };
        }
    }
    Texture8 {
        width,
        height,
        indices,
        palettes: texture.palettes.clone(),
        stp: texture.stp.clone(),
    }
}

/// Split an encoded stream into rows of at most `max_cells` glyph cells,
/// breaking at the last space of a row when there is one.
///
/// The terminators end the stream; a `0xF8`/`0xF9`/`0xFA` pair counts as one
/// cell, `0xFB` as none.
pub fn wrap_cells(bytes: &[u8], max_cells: usize) -> Vec<&[u8]> {
    let max_cells = max_cells.max(1);
    let mut rows = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let mut index = 0;
        let mut cells = 0;
        let mut last_space = None;
        while index < rest.len() {
            let byte = rest[index];
            if byte == 0x01 || byte == 0x07 {
                // The terminator closes the stream; the rest is the last row.
                index = rest.len();
                break;
            }
            let step = match byte {
                0xF8..=0xFA => 2,
                _ => 1,
            };
            let width = usize::from(byte != 0xFB);
            if cells + width > max_cells {
                break;
            }
            if byte == 0x00 {
                last_space = Some(index);
            }
            cells += width;
            index = (index + step).min(rest.len());
        }
        if index >= rest.len() {
            rows.push(rest);
            break;
        }
        let cut = match last_space {
            Some(space) if space > 0 => space,
            _ => index.max(1),
        };
        rows.push(&rest[..cut]);
        rest = &rest[cut..];
        // The space the row broke at does not start the next one.
        if rest.first() == Some(&0x00) {
            rest = &rest[1..];
        }
    }
    rows
}

/// Split an encoded stream into rows of at most `max_width` pixels, breaking
/// at the last space of a row when there is one.
///
/// Mirrors [`wrap_cells`] but budgets by the steps' advances under `tight`
/// metrics, so a wrapped row never runs past the frame when the glyphs are
/// narrower than their cells.
pub fn wrap_pixels<'a>(bytes: &'a [u8], max_width: i32, font: &Font, tight: bool) -> Vec<&'a [u8]> {
    let budget = max_width.max(1);
    let mut rows = Vec::new();
    let mut rest = bytes;
    while !rest.is_empty() {
        let mut index = 0;
        let mut width = 0;
        let mut last_space = None;
        while index < rest.len() {
            let byte = rest[index];
            if byte == 0x01 || byte == 0x07 {
                // The terminator closes the stream; the rest is the last row.
                index = rest.len();
                break;
            }
            let step = match byte {
                0xF8..=0xFA => 2,
                _ => 1,
            };
            let advance = font.step_advance(tight, &rest[index..]);
            if width + advance > budget {
                break;
            }
            if byte == 0x00 {
                last_space = Some(index);
            }
            width += advance;
            index = (index + step).min(rest.len());
        }
        if index >= rest.len() {
            rows.push(rest);
            break;
        }
        let cut = match last_space {
            Some(space) if space > 0 => space,
            _ => index.max(1),
        };
        rows.push(&rest[..cut]);
        rest = &rest[cut..];
        // The space the row broke at does not start the next one.
        if rest.first() == Some(&0x00) {
            rest = &rest[1..];
        }
    }
    rows
}

/// The longest prefix of `bytes` that draws in at most `max_width` pixels.
///
/// The pixel-budget analogue of the cell clip the debug overlay uses; the
/// terminators end the stream and `0xFB` takes no width.
pub fn fit_pixels<'a>(bytes: &'a [u8], max_width: i32, font: &Font, tight: bool) -> &'a [u8] {
    let budget = max_width.max(0);
    let mut index = 0;
    let mut width = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == 0x01 || byte == 0x07 {
            break;
        }
        let step = match byte {
            0xF8..=0xFA => 2,
            _ => 1,
        };
        let advance = font.step_advance(tight, &bytes[index..]);
        if width + advance > budget {
            break;
        }
        width += advance;
        index = (index + step).min(bytes.len());
    }
    &bytes[..index]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_image(width: u32, height: u32, color: [u8; 4]) -> crate::state::Image {
        crate::state::Image {
            width,
            height,
            rgba: color.repeat((width * height) as usize),
        }
    }

    fn metrics_jpn() -> FontMetrics {
        FontDef::japanese().metrics
    }

    fn metrics_usa() -> FontMetrics {
        FontDef::western().metrics
    }

    fn steps(bytes: &[u8], metrics: FontMetrics) -> Vec<Glyph> {
        Glyphs::new(bytes, metrics).collect()
    }

    /// A 768x48 sheet with one white glyph cell filled at `(u, v)`.
    fn sheet_with_cell(u: i32, v: i32) -> Texture8 {
        let width = 768u32;
        let height = 48u32;
        let mut indices = vec![0u8; (width * height) as usize];
        for y in v..v + GLYPH_HEIGHT {
            for x in u..u + 14 {
                indices[(y as u32 * width + x as u32) as usize] = 1;
            }
        }
        let mut palettes = vec![[0u8; 4]; crate::model::PALETTE_ROW_LEN];
        palettes[1] = [255, 255, 255, 255];
        Texture8 {
            width,
            height,
            indices,
            palettes,
            stp: Vec::new(),
        }
    }

    /// A full 768x256 sheet with a white glyph cell at every `(u, v)`.
    fn sheet_with_cells(cells: &[(i32, i32)]) -> Texture8 {
        let width = 768u32;
        let height = 256u32;
        let mut indices = vec![0u8; (width * height) as usize];
        for &(u, v) in cells {
            for y in v..v + GLYPH_HEIGHT {
                for x in u..u + 14 {
                    indices[(y as u32 * width + x as u32) as usize] = 1;
                }
            }
        }
        let mut palettes = vec![[0u8; 4]; crate::model::PALETTE_ROW_LEN];
        palettes[1] = [255, 255, 255, 255];
        Texture8 {
            width,
            height,
            indices,
            palettes,
            stp: Vec::new(),
        }
    }

    /// A 768x256 sheet with an ink strip spanning columns `x0..=x1` of each
    /// cell at `(u, v)`.
    fn sheet_with_ink(cells: &[(i32, i32, i32, i32)]) -> Texture8 {
        let width = 768u32;
        let height = 256u32;
        let mut indices = vec![0u8; (width * height) as usize];
        for &(u, v, x0, x1) in cells {
            for y in v..v + GLYPH_HEIGHT {
                for x in u + x0..=u + x1 {
                    indices[(y as u32 * width + x as u32) as usize] = 1;
                }
            }
        }
        let mut palettes = vec![[0u8; 4]; crate::model::PALETTE_ROW_LEN];
        palettes[1] = [255, 255, 255, 255];
        Texture8 {
            width,
            height,
            indices,
            palettes,
            stp: Vec::new(),
        }
    }

    /// The metric of the plain `byte` on the left page.
    fn metric(font: &Font, byte: u8) -> GlyphMetric {
        let byte = usize::from(byte);
        font.glyph_table.get(0, 2 + byte / 18, byte % 18)
    }

    #[test]
    fn the_japanese_sheet_uses_classic_rebirths_widths() {
        // CR's Japanese-mode table (issue #63), whatever ink the sheet has.
        let font = Font::new(sheet_with_ink(&[]), FontDef::japanese());
        let cr = |indent, advance| GlyphMetric { indent, advance };
        // The space is 8px and the digits a monospaced 11px.
        assert_eq!(metric(&font, 0x00), cr(0, 8));
        assert_eq!(metric(&font, 0x0C), cr(1, 11));
        assert_eq!(metric(&font, 0x15), cr(1, 11));
        // ':' 'I' 'i' and the long vowel mark 'ー' are proportional.
        assert_eq!(metric(&font, 0x16), cr(5, 4));
        assert_eq!(metric(&font, 0x25), cr(4, 6));
        assert_eq!(metric(&font, 0x45), cr(4, 5));
        assert_eq!(metric(&font, 0x3B), cr(1, 11));
        // '/' and the kana keep the full cell.
        assert_eq!(metric(&font, 0x38), GlyphMetric::full(14));
        assert_eq!(metric(&font, 0x57), GlyphMetric::full(14));
        // The right page is all full cells.
        assert_eq!(font.advance(true, &[0xF9, 0x09]), 14);
        // Without the tight flag the sheet keeps the original's 14px cells.
        assert_eq!(font.advance(false, &[0x0C, 0x16, 0x45]), 42);
    }

    #[test]
    fn tight_glyphs_use_the_table_advance_and_indent() {
        let font = Font::new(sheet_with_ink(&[]), FontDef::japanese());
        let tight = Glyphs::new(&[0x45], font.metrics)
            .tight(&font.glyph_table)
            .next()
            .unwrap();
        assert_eq!((tight.indent, tight.advance), (4, 5));
        // Without the table the glyph fills its cell.
        let full = Glyphs::new(&[0x45], font.metrics).next().unwrap();
        assert_eq!((full.indent, full.advance), (0, 14));
        // `Font::indent` is the first glyph's, under the metrics asked for.
        assert_eq!(font.indent(true, &[0x45, 0x25]), 4);
        assert_eq!(font.indent(false, &[0x45]), 0);
        assert_eq!(font.indent(true, &[]), 0);
        // The space advances 8 under the table, 14 without it.
        assert_eq!(font.advance(true, &[0x00]), 8);
        assert_eq!(font.advance(false, &[0x00]), 14);
        // The half advance stays half the cell.
        assert_eq!(font.advance(true, &[0xFF]), 7);
    }

    #[test]
    fn extended_glyphs_take_the_selected_cells_metric() {
        // `.` is `0xF8 0x1C`, CR's cell 0x106: indent 2, width 4. CR's draw
        // skips an `0xF8` cell's indent shift but still advances past it, so
        // the cell draws at the cursor and moves it 6px.
        let font = Font::new(sheet_with_ink(&[]), FontDef::japanese());
        let glyph = Glyphs::new(&[0xF8, 0x1C], font.metrics)
            .tight(&font.glyph_table)
            .next()
            .unwrap();
        assert_eq!((glyph.u, glyph.v), (140, 224));
        assert_eq!((glyph.indent, glyph.advance), (0, 6));
        assert_eq!(font.advance(true, &[0xF8, 0x1C]), 6);
        // Off the tight path it is a full cell.
        assert_eq!(font.advance(false, &[0xF8, 0x1C]), 14);
    }

    #[test]
    fn classic_rebirths_measure_keeps_its_quirks() {
        let font = Font::new(sheet_with_ink(&[]), FontDef::japanese());
        // Plain cells measure their table width: "1:" is 11 + 4.
        assert_eq!(font.classic_rebirth_width(&[0x0D, 0x16]), 15);
        // An `0xF8` cell counts its width without the indent it draws past.
        assert_eq!(font.classic_rebirth_width(&[0xF8, 0x1C]), 4);
        assert_eq!(font.advance(true, &[0xF8, 0x1C]), 6);
        // A right-page cell counts a full cell and then its operand as a code
        // of its own: `館` (`0xF9 0x09`) measures 14 + the 8px of cell 0x09.
        assert_eq!(font.classic_rebirth_width(&[0xF9, 0x09]), 22);
        assert_eq!(font.advance(true, &[0xF9, 0x09]), 14);
        // Spacing codes count nothing and the terminators end the line.
        assert_eq!(font.classic_rebirth_width(&[0x0D, 0xFB, 0x0D]), 22);
        assert_eq!(font.classic_rebirth_width(&[0x0D, 0x01, 0x0D]), 11);
        // The Western sheet measures by its own table.
        let western = Font::new(
            Texture8 {
                width: 256,
                height: 256,
                indices: vec![0; 256 * 256],
                palettes: vec![[0u8; 4]; crate::model::PALETTE_ROW_LEN],
                stp: Vec::new(),
            },
            FontDef::western(),
        );
        assert_eq!(western.classic_rebirth_width(&[0x25, 0x1D]), 13);
    }

    #[test]
    fn wrap_pixels_budgets_by_the_advances() {
        // 'i' 0x45 has a 5px advance and a 14px full width on this sheet.
        let font = Font::new(sheet_with_ink(&[]), FontDef::japanese());
        let text = [0x45, 0x45, 0x45, 0x45];
        // Four 5px glyphs fit in 40px tight; the full cells fit only two.
        assert_eq!(wrap_pixels(&text, 40, &font, true), [text.as_slice()]);
        assert_eq!(
            wrap_pixels(&text, 40, &font, false),
            [&text[..2], &text[2..]]
        );
    }

    #[test]
    fn fit_pixels_clips_at_the_budget() {
        let font = Font::new(sheet_with_ink(&[]), FontDef::japanese());
        let text = [0x45, 0x45, 0x45];
        // Two 5px glyphs fit in 14px, and so does one 14px glyph.
        assert_eq!(fit_pixels(&text, 14, &font, true), &text[..2]);
        assert_eq!(fit_pixels(&text, 14, &font, false), &text[..1]);
        // The terminators end the stream.
        assert_eq!(fit_pixels(&[0x45, 0x01, 0x45], 100, &font, false), &[0x45]);
    }

    #[test]
    fn metrics_follow_the_sheet_width() {
        let jpn = metrics_jpn();
        assert_eq!(jpn.glyph_w, 14);
        assert_eq!(jpn.left_margin, 0x22);
        assert_eq!(jpn.text_y, 181);
        assert_eq!(jpn.menu_y, 186);

        let usa = metrics_usa();
        assert_eq!(usa.glyph_w, 8);
        assert_eq!(usa.left_margin, 0x30);
        assert_eq!(usa.text_y, 181);
        assert_eq!(usa.menu_y, 186);
    }

    #[test]
    fn plain_bytes_address_the_left_page_grid() {
        let decoded = steps(&[0x1D], metrics_jpn());
        assert_eq!(decoded.len(), 1);
        assert_eq!(
            decoded[0],
            Glyph {
                u: 154,
                v: 42,
                width: 14,
                height: 14,
                advance: 14,
                missing: false,
                indent: 0,
            }
        );

        let decoded = steps(&[0x0C], metrics_jpn());
        assert_eq!(decoded[0].u, 168);
        assert_eq!(decoded[0].v, 28);
    }

    #[test]
    fn wrap_cells_breaks_at_spaces_and_cell_limits() {
        // `A B`: `A` = 0x1D, space = 0x00, `B` = 0x1E, terminator 0x01.
        let bytes = [0x1D, 0x00, 0x1E, 0x01];
        assert_eq!(
            wrap_cells(&bytes, 10),
            vec![[0x1D, 0x00, 0x1E, 0x01].as_slice()]
        );
        assert_eq!(
            wrap_cells(&bytes, 2),
            vec![[0x1D].as_slice(), [0x1E, 0x01].as_slice()]
        );

        // An extended glyph pair counts as one cell.
        let bytes = [0xF9, 0x09, 0x1D, 0x00, 0x1E];
        assert_eq!(
            wrap_cells(&bytes, 2),
            vec![[0xF9, 0x09, 0x1D].as_slice(), [0x1E].as_slice()]
        );

        // `0xFB` takes no cell.
        let bytes = [0x1D, 0xFB, 0x1E, 0x1D];
        assert_eq!(
            wrap_cells(&bytes, 2),
            vec![[0x1D, 0xFB, 0x1E].as_slice(), [0x1D].as_slice()]
        );
    }

    #[test]
    fn the_missing_glyph_cell_is_a_hollow_box() {
        let font = Font::new(sheet_with_cell(168, 28), FontDef::japanese());
        let glyph = Glyphs::new(&crate::charset::MISSING, font.metrics)
            .next()
            .expect("the missing sequence decodes to a cell");
        assert!(glyph.visible());
        assert!(glyph.missing);
        let pixel = |x: i32, y: i32| {
            font.missing.indices[(y as u32 * font.missing.width + x as u32) as usize]
        };
        assert_ne!(pixel(glyph.u, glyph.v), 0, "top-left corner");
        assert_ne!(
            pixel(glyph.u + glyph.width - 1, glyph.v),
            0,
            "top-right corner"
        );
        assert_ne!(
            pixel(glyph.u, glyph.v + glyph.height - 1),
            0,
            "bottom-left corner"
        );
        assert_eq!(
            pixel(glyph.u + glyph.width / 2, glyph.v + glyph.height / 2),
            0,
            "the middle stays hollow"
        );
    }

    #[test]
    fn font_new_leaves_the_sheet_byte_identical() {
        // The shipped 0x0B cell is the real ▼ the message machine draws; the
        // constructor must not paint over it (or anywhere else).
        let sheet = sheet_with_cells(&[(154, 28)]);
        let before = sheet.clone();
        let font = Font::new(sheet, FontDef::japanese());
        assert_eq!(font.texture, before, "Font::new mutated the decoded sheet");
    }

    #[test]
    fn item_54s_lead_in_pair_still_decodes_to_the_sheet_cell() {
        // The ja-JP table spells ITEM_54_NAME with `0xFA 0x3B` — the sheet's
        // one blank, unnamed cell — so that pair must stay an ordinary sheet
        // sample at (326, 238), not become the missing box.
        let decoded = steps(&[0xFA, 0x3B], metrics_jpn());
        assert_eq!(decoded.len(), 1);
        assert!(!decoded[0].missing);
        assert_eq!((decoded[0].u, decoded[0].v), (326, 238));
    }

    #[test]
    fn draw_text_samples_the_sheet_for_0x0b_and_the_box_for_missing() {
        // A sheet with the ▼ at the 0x0B cell (white) and a distinct ink for
        // the synthetic box's palette index.
        let mut sheet = sheet_with_cell(154, 28);
        sheet.palettes[8] = [9, 8, 7, 255];
        let font = Font::new(sheet, FontDef::japanese());

        fn pixel(framebuffer: &Framebuffer, x: i32, y: i32) -> [u8; 4] {
            let offset = (y as usize * 320 + x as usize) * 4;
            framebuffer.rgba[offset..offset + 4].try_into().unwrap()
        }

        // Byte 0x0B draws the sheet's arrow, not the box.
        let mut framebuffer = Framebuffer::new();
        font.draw_text(&mut framebuffer, 10, 10, Tint::White, 2, &[0x0B], false);
        assert_eq!(pixel(&framebuffer, 10, 10), [255, 255, 255, 255]);

        // The reserved missing sequence draws the synthetic hollow box.
        let mut framebuffer = Framebuffer::new();
        font.draw_text(
            &mut framebuffer,
            10,
            10,
            Tint::White,
            2,
            &crate::charset::MISSING,
            false,
        );
        assert_eq!(pixel(&framebuffer, 10, 10), [9, 8, 7, 255], "box edge");
        assert_eq!(pixel(&framebuffer, 17, 17), [0, 0, 0, 0], "box hollow");
    }

    #[test]
    fn extended_pages_use_their_own_rows() {
        let f8 = steps(&[0xF8, 20], metrics_jpn());
        assert_eq!(f8[0].u, 28);
        assert_eq!(f8[0].v, 224);

        let f9 = steps(&[0xF9, 20], metrics_jpn());
        assert_eq!(f9[0].u, 256 + 28);
        assert_eq!(f9[0].v, 14);

        let fa = steps(&[0xFA, 20], metrics_jpn());
        assert_eq!(fa[0].u, 256 + 28);
        assert_eq!(fa[0].v, 210);
    }

    #[test]
    fn western_glyphs_sit_in_fourteen_pixel_cells() {
        // Classic REbirth's sheet keeps the Japanese 14px grid; only the
        // advance is narrower.
        let f8 = steps(&[0xF8, 20], metrics_usa());
        assert_eq!(f8[0].u, 28);
        assert_eq!(f8[0].v, 224);
        assert_eq!(f8[0].width, 14);

        let plain = steps(&[0x1D], metrics_usa());
        assert_eq!(plain[0].u, 11 * 14);
        assert_eq!(plain[0].v, 42);
    }

    #[test]
    fn space_no_op_half_advance_and_end_bytes() {
        let space = steps(&[0x00], metrics_jpn());
        assert_eq!(space.len(), 1);
        assert!(!space[0].visible());
        assert_eq!(space[0].advance, 14);

        // 0xFB is a true no-op: it neither draws nor advances.
        let no_op = steps(&[0xFB, 0x0C], metrics_jpn());
        assert_eq!(no_op.len(), 1);
        assert!(no_op[0].visible());
        assert_eq!(no_op[0].u, 168);

        let half = steps(&[0xFF], metrics_jpn());
        assert_eq!(half.len(), 1);
        assert!(!half[0].visible());
        assert_eq!(half[0].advance, 7);
        assert_eq!(steps(&[0xFF], metrics_usa())[0].advance, 4);

        assert_eq!(steps(&[0x0C, 0x01], metrics_jpn()).len(), 1);
        assert_eq!(steps(&[0x0C, 0x07], metrics_jpn()).len(), 1);
        assert!(steps(&[0x01], metrics_jpn()).is_empty());
        assert!(steps(&[0x07], metrics_jpn()).is_empty());
    }

    #[test]
    fn encoded_letters_draw_their_own_cells() {
        // The game-text encoding spells L and M as 0x28/0x29 — the sheet's
        // letters — while the round parentheses are the 0xF8 0x16/0x17 cells.
        // The message and item-name renderers must sample what the encoding
        // says, or "Lockpick" draws "(ockpick" (issue #28).
        let l = steps(&[0x28], metrics_jpn());
        assert_eq!((l[0].u, l[0].v), (4 * 14, 28 + 2 * 14));
        let m = steps(&[0x29], metrics_jpn());
        assert_eq!((m[0].u, m[0].v), (5 * 14, 28 + 2 * 14));

        let open = steps(&[0xF8, 0x16], metrics_jpn());
        assert_eq!((open[0].u, open[0].v), (56, 224));
        let close = steps(&[0xF8, 0x17], metrics_jpn());
        assert_eq!((close[0].u, close[0].v), (70, 224));

        // The measure path follows the same cells: 0x28 spends the letter
        // cell's 12px advance, where the parenthesis cell's is the full 14.
        let font = Font::new(sheet_with_ink(&[]), FontDef::japanese());
        assert_eq!(font.advance(true, &[0x28]), 12, "the letter's advance");
        assert_eq!(
            font.advance(true, &[0xF8, 0x16]),
            14,
            "the parenthesis' advance"
        );
    }

    #[test]
    fn a_font_without_the_clocks_quote_draws_its_own() {
        use crate::convert_re2::STRAIGHT_QUOTE;
        assert_eq!(western().clock_quote(), 0x19);
        let mut sheet = western().texture;
        let cell = usize::from(STRAIGHT_QUOTE);
        let (u, v) = (cell % 18 * 14, 28 + cell / 18 * 14);
        sheet.indices[(v + 3) * 256 + u + 2] = 1;
        let converted = Font::new(sheet.clone(), FontDef::western());
        assert_eq!(converted.clock_quote(), STRAIGHT_QUOTE);
        // The Japanese script has a kana in the cell.
        let mut japanese = FontDef::western();
        japanese.script = crate::charset::Script::Japanese;
        assert_eq!(Font::new(sheet, japanese).clock_quote(), 0x19);
    }

    #[test]
    fn the_western_sheet_uses_classic_rebirths_widths() {
        // The Western sheet's advances come from Classic REbirth's width
        // table whatever the tight flag says, and never from the ink
        // (issue #32, #63).
        let font = Font::new(
            Texture8 {
                width: 256,
                height: 256,
                indices: vec![0; 256 * 256],
                palettes: vec![[0u8; 4]; crate::model::PALETTE_ROW_LEN],
                stp: Vec::new(),
            },
            FontDef::western(),
        );
        assert_eq!(font.script(), crate::charset::Script::Latin);
        assert_eq!(font.metrics.glyph_w, 8);
        // `I` is plain cell 0x25: CR draws it 2px left and advances 5.
        assert_eq!(font.advance(true, &[0x25]), 5);
        assert_eq!(font.advance(false, &[0x25]), 5);
        let i: Vec<Glyph> = font.glyphs(false, &[0x25]).collect();
        assert_eq!((i[0].u, i[0].v), (14, 56));
        assert_eq!(i[0].indent, 2);
        // `A` (0x1D) keeps the default 8px advance.
        assert_eq!(font.advance(false, &[0x1D]), 8);

        // The Japanese sheet takes CR's Japanese table only when tight.
        let jpn = Font::new(sheet_with_ink(&[]), FontDef::japanese());
        assert_eq!(jpn.script(), crate::charset::Script::Japanese);
        assert_eq!(jpn.advance(true, &[0x25]), 6, "CR's Japanese width");
        assert_eq!(jpn.advance(false, &[0x25]), 14);
    }

    #[test]
    fn ascii_parentheses_remap_to_the_sheet_paren_cells() {
        // `PrintText8x14`'s buffer is ASCII: 40/41 are `(` and `)`, which the
        // remap sends to the sheet's round parentheses. The ASCII letter L —
        // byte 76, the cell the game-text encoding also spells 0x28 — is
        // untouched by it.
        let metrics = metrics_jpn();
        let open: Vec<Glyph> = Glyphs::text_8x14(&[0x28], metrics).collect();
        assert_eq!((open[0].u, open[0].v), (56, 224));
        let close: Vec<Glyph> = Glyphs::text_8x14(&[0x29], metrics).collect();
        assert_eq!((close[0].u, close[0].v), (70, 224));
        let l: Vec<Glyph> = Glyphs::text_8x14(b"L", metrics).collect();
        assert_eq!((l[0].u, l[0].v), (4 * 14, 28 + 2 * 14));
    }

    #[test]
    fn truncated_extended_sequence_ends_the_stream() {
        assert!(steps(&[0xF8], metrics_jpn()).is_empty());
        assert!(steps(&[0xF9], metrics_jpn()).is_empty());
        assert_eq!(steps(&[0x0C, 0xFA], metrics_jpn()).len(), 1);
    }

    #[test]
    fn draw_text_places_glyphs_at_the_cursor() {
        let font = Font::new(sheet_with_cell(168, 28), FontDef::japanese());
        let mut framebuffer = Framebuffer::new();

        font.draw_text(&mut framebuffer, 10, 10, Tint::Green, 2, &[0x0C], false);

        fn pixel(framebuffer: &Framebuffer, x: usize, y: usize) -> [u8; 4] {
            let offset = (y * 320 + x) * 4;
            framebuffer.rgba[offset..offset + 4].try_into().unwrap()
        }
        assert_eq!(pixel(&framebuffer, 10, 10), [0, 255, 0, 255]);
        assert_eq!(pixel(&framebuffer, 23, 23), [0, 255, 0, 255]);
        assert_eq!(pixel(&framebuffer, 24, 10), [0, 0, 0, 0]);
        assert_eq!(pixel(&framebuffer, 10, 24), [0, 0, 0, 0]);

        // A space advances one cell; the second glyph lands at x=38.
        font.draw_text(
            &mut framebuffer,
            10,
            30,
            Tint::White,
            2,
            &[0x0C, 0x00, 0x0C],
            false,
        );
        assert_eq!(pixel(&framebuffer, 10, 30), [255, 255, 255, 255]);
        assert_eq!(pixel(&framebuffer, 24, 30), [0, 0, 0, 0]);
        assert_eq!(pixel(&framebuffer, 38, 30), [255, 255, 255, 255]);

        // Brightness 15 dims the white glyph to 127.
        font.draw_text(&mut framebuffer, 10, 50, Tint::White, 15, &[0x0C], false);
        assert_eq!(pixel(&framebuffer, 10, 50), [127, 127, 127, 255]);
    }

    #[test]
    fn draw_text_fit_condenses_only_a_line_wider_than_the_budget() {
        let font = Font::new(sheet_with_cell(168, 28), FontDef::japanese());
        let line = [0x0C, 0x0C, 0x0C];
        let inked = |framebuffer: &Framebuffer| -> Vec<usize> {
            (0..320)
                .filter(|&x| framebuffer.rgba[(10 * 320 + x) * 4 + 3] != 0)
                .collect()
        };

        // Three 14px cells advance 42px: a 42px budget draws them untouched.
        let mut plain = Framebuffer::new();
        font.draw_text(&mut plain, 10, 10, Tint::White, 0, &line, false);
        let mut roomy = Framebuffer::new();
        font.draw_text_fit(&mut roomy, 10, 10, Tint::White, 0, &line, false, 42);
        assert_eq!(plain.rgba, roomy.rgba);
        assert_eq!(inked(&plain), (10..52).collect::<Vec<_>>());

        // A 21px budget halves every position and width: the ink spans
        // exactly x 10..31 with no gap and nothing past the window.
        let mut condensed = Framebuffer::new();
        font.draw_text_fit(&mut condensed, 10, 10, Tint::White, 0, &line, false, 21);
        assert_eq!(inked(&condensed), (10..31).collect::<Vec<_>>());
    }

    #[test]
    fn draw_text_draws_no_drop_shadow() {
        let font = Font::new(sheet_with_cell(168, 28), FontDef::japanese());
        fn pixel(framebuffer: &Framebuffer, x: i32, y: i32) -> [u8; 4] {
            let offset = (y as usize * 320 + x as usize) * 4;
            framebuffer.rgba[offset..offset + 4].try_into().unwrap()
        }
        // Over a 200 grey page the text pass paints 127 grey at brightness
        // 15, and the column one past the glyph's right edge keeps the page.
        for brightness in [2, 15] {
            let mut framebuffer = Framebuffer::new();
            framebuffer.blit(&solid_image(320, 240, [200, 200, 200, 255]));
            font.draw_text(
                &mut framebuffer,
                10,
                10,
                Tint::White,
                brightness,
                &[0x0C],
                false,
            );
            if brightness == 15 {
                assert_eq!(pixel(&framebuffer, 10, 10), [127, 127, 127, 255]);
            }
            assert_eq!(pixel(&framebuffer, 24, 11), [200, 200, 200, 255]);
        }
    }

    #[test]
    fn a_tinted_row_draws_the_sheets_colour_under_it_rounded() {
        fn pixel(framebuffer: &Framebuffer, x: i32, y: i32) -> [u8; 3] {
            let offset = (y as usize * 320 + x as usize) * 4;
            framebuffer.rgba[offset..offset + 3].try_into().unwrap()
        }
        // RE2's white, and its green and blue rows.
        let mut sheet = sheet_with_ink(&[(168, 28, 0, 13)]);
        sheet.palettes[1] = [206, 206, 189, 255];
        sheet.palettes[8] = [57, 49, 74, 255];
        let mut def = FontDef::japanese();
        def.tints[1] = Some([0, 100, 5]);
        def.tints[4] = Some([15, 50, 128]);
        let font = Font::new(sheet.clone(), def);
        let drawn = |font: &Font, tint: Tint| {
            let mut framebuffer = Framebuffer::new();
            font.draw_text(&mut framebuffer, 10, 10, tint, 2, &[0x0C], false);
            pixel(&framebuffer, 10, 10)
        };
        assert_eq!(drawn(&font, Tint::White), [206, 206, 189]);
        // 206 x 200 / 255 is 161.6: 162, where the engine's own tint floors
        // it, as it does a colour of the caller's own, the row's or not.
        assert_eq!(drawn(&font, Tint::Green), [0, 162, 7]);
        assert_eq!(drawn(&font, Tint::Rgb(0, 200, 10)), [0, 161, 7]);
        assert_eq!(font.tinted(Tint::Rgb(0, 200, 10)).0, 0);
        assert!(font.tints_row(1) && font.tints_row(4));
        assert!(
            !font.tints_row(0) && !font.tints_row(2) && !font.tints_row(5) && !font.tints_row(-1)
        );
        assert_eq!(font.tinted(Tint::Green), (1, Tint::White, [0, 200, 10]));
        // Twice 128 is capped: the blue's own channel is the sheet's.
        assert_eq!(drawn(&font, Tint::Yellow), [24, 81, 189]);
        assert_eq!(font.tinted(Tint::Yellow), (4, Tint::White, [30, 100, 255]));
        // The box of a glyph the sheet lacks is its ink (index 8) in the
        // row's palette, rounded as the text around it is: 57 x 30 / 255 is
        // 6.7.
        let boxed = |font: &Font, tint: Tint| {
            let mut framebuffer = Framebuffer::new();
            font.draw_text(
                &mut framebuffer,
                10,
                10,
                tint,
                2,
                &crate::charset::MISSING,
                false,
            );
            pixel(&framebuffer, 10, 10)
        };
        assert_eq!(boxed(&font, Tint::Yellow), [7, 19, 74]);
        assert_eq!(boxed(&font, Tint::White), [57, 49, 74]);
        assert_eq!(boxed(&font, Tint::Red), [57, 0, 0]);
        // A dimmed box is its row's ink dimmed as its text is, whatever the
        // ink's transparency bit says: text draws opaque.
        let mut marked = sheet.clone();
        marked.stp = vec![false; PALETTE_ROW_LEN];
        marked.stp[1] = true;
        marked.stp[8] = true;
        let mut def = FontDef::japanese();
        def.tints[4] = Some([15, 50, 128]);
        let marked = Font::new(marked, def);
        let dimmed = |bytes: &[u8]| {
            let mut framebuffer = Framebuffer::new();
            marked.draw_text(&mut framebuffer, 10, 10, Tint::Yellow, 15, bytes, false);
            pixel(&framebuffer, 10, 10)
        };
        assert_eq!(dimmed(&crate::charset::MISSING), [3, 9, 37]);
        assert_eq!(dimmed(&[0x0C]), [12, 40, 94]);
        // A row the description leaves alone is the engine's tint.
        assert_eq!(drawn(&font, Tint::Red), [206, 0, 0]);
        assert_eq!(drawn(&font, Tint::Grey), [164, 164, 151]);
        assert_eq!(font.tinted(Tint::Red), (0, Tint::Red, [255, 0, 0]));
        // The sheet's texels and first row are as they were decoded.
        assert_eq!(font.texture.indices, sheet.indices);
        assert_eq!(font.texture.palettes[..PALETTE_ROW_LEN], sheet.palettes[..]);
        assert_eq!(font.texture.palettes.len(), 5 * PALETTE_ROW_LEN);
        assert_eq!(font.texture.palette(2, 1), [206, 206, 189, 255]);
        // A font with no tint keeps its palette and the engine's tints.
        let plain = Font::new(sheet.clone(), FontDef::japanese());
        assert_eq!(plain.texture.palettes, sheet.palettes);
        assert_eq!(drawn(&plain, Tint::Green), [0, 206, 0]);
        assert_eq!(drawn(&plain, Tint::Rgb(0, 200, 10)), [0, 161, 7]);
        assert_eq!(boxed(&plain, Tint::Yellow), [57, 49, 0]);
        assert!(!plain.tints_row(1));
    }

    #[test]
    fn draw_text_draws_every_page_and_tint() {
        // Ink at the plain 0x0C, 0xF8, 0xF9 and 0xFA coordinates filling the
        // cell, and split halves at the plain 0x28 letter and the 0xF8 0x16
        // parenthesis beside it, so the step sequence below also shows which
        // of the two cells 0x28 sampled.
        let font = Font::new(
            sheet_with_ink(&[
                (168, 28, 0, 13),
                (28, 224, 0, 13),
                (256 + 28, 14, 0, 13),
                (256 + 28, 210, 0, 13),
                (56, 56, 0, 4),
                (56, 224, 5, 13),
            ]),
            FontDef::japanese(),
        );

        fn pixel(framebuffer: &Framebuffer, x: i32, y: i32) -> [u8; 4] {
            let offset = (y as usize * 320 + x as usize) * 4;
            framebuffer.rgba[offset..offset + 4].try_into().unwrap()
        }

        let mut framebuffer = Framebuffer::new();
        for (line, tint) in [
            Tint::White,
            Tint::Green,
            Tint::Red,
            Tint::Grey,
            Tint::Yellow,
        ]
        .into_iter()
        .enumerate()
        {
            let y = line as i32 * 16;
            font.draw_text(&mut framebuffer, 10, y, tint, 2, &[0x0C], false);
            assert_eq!(
                pixel(&framebuffer, 10, y),
                [tint.rgb()[0], tint.rgb()[1], tint.rgb()[2], 255],
                "tint {tint:?}"
            );
        }

        // One glyph per byte step: plain, the two extended pages, the plain
        // letter and the parenthesis pair; the end byte draws nothing further.
        // Cells 0..=3 are inked from their left edge.
        font.draw_text(
            &mut framebuffer,
            10,
            100,
            Tint::White,
            2,
            &[0x0C, 0xF8, 20, 0xF9, 20, 0xFA, 20, 0x28, 0xF8, 0x16, 0x01],
            false,
        );
        for column in 0..4 {
            assert_eq!(
                pixel(&framebuffer, 10 + column * 14, 100),
                [255, 255, 255, 255]
            );
        }
        // The 0x28 step draws the letter's half of its own cell (cell 4) and
        // leaves the parenthesis' half alone; the 0xF8 0x16 step (cell 5)
        // swaps the two.
        assert_eq!(
            pixel(&framebuffer, 10 + 4 * 14 + 2, 100),
            [255, 255, 255, 255],
            "the letter cell's ink"
        );
        assert_eq!(
            pixel(&framebuffer, 10 + 4 * 14 + 8, 100),
            [0, 0, 0, 0],
            "the parenthesis cell is not sampled"
        );
        assert_eq!(
            pixel(&framebuffer, 10 + 5 * 14 + 2, 100),
            [0, 0, 0, 0],
            "the parenthesis step leaves the letter's half alone"
        );
        assert_eq!(
            pixel(&framebuffer, 10 + 5 * 14 + 8, 100),
            [255, 255, 255, 255],
            "the parenthesis cell's ink"
        );
        assert_eq!(pixel(&framebuffer, 10 + 6 * 14, 100), [0, 0, 0, 0]);
    }

    #[test]
    fn the_lockpick_message_draws_its_l_as_a_letter() {
        // Issue #28: "You have used the lockpick." drew "(ockpick". The item
        // name is encoded through the charset, whose L is the plain 0x28 —
        // the letter cell, never the parenthesis the ASCII path's remap
        // selects. Two disjoint ink strips tell the two cells apart at draw
        // time: the letter covers columns 0..=3, the parenthesis 4..=6.
        let font = Font::new(
            sheet_with_ink(&[(56, 56, 0, 3), (56, 224, 4, 6)]),
            FontDef::japanese(),
        );
        let mut name = Vec::new();
        crate::charset::encode("Lockpick", crate::charset::Script::Japanese, &mut name);
        assert_eq!(name[0], 0x28, "the charset spells L as 0x28");

        fn pixel(framebuffer: &Framebuffer, x: usize) -> [u8; 4] {
            let offset = x * 4;
            framebuffer.rgba[offset..offset + 4].try_into().unwrap()
        }
        // Brightness 0 is the full-brightness render, so the cell's ink is
        // exactly the sheet's.
        let mut framebuffer = Framebuffer::new();
        font.draw_text(&mut framebuffer, 0, 0, Tint::White, 0, &name, false);
        assert_eq!(
            pixel(&framebuffer, 2),
            [255, 255, 255, 255],
            "the letter's first column is inked"
        );
        assert_eq!(
            pixel(&framebuffer, 5),
            [0, 0, 0, 0],
            "the parenthesis' ink is not sampled"
        );
    }

    #[test]
    #[ignore = "requires ARKLAY_RE1_PACK"]
    fn real_font_new_leaves_the_shipped_sheet_untouched() {
        let Some(path) = std::env::var("ARKLAY_RE1_PACK").ok() else {
            return;
        };
        let pack = crate::pack::Pack::open(std::path::Path::new(&path)).unwrap();
        let asset = pack
            .read_asset(&xml::stem(JAPANESE_ID), AssetClass::Image)
            .unwrap()
            .unwrap();
        let sheet =
            crate::assets::decode_texture(&asset, crate::assets::Geometry::Shipped).unwrap();
        let before = sheet.clone();
        let font = Font::new(sheet, FontDef::japanese());
        assert_eq!(
            font.texture, before,
            "Font::new mutated the decoded Japanese sheet"
        );

        // The shipped 0x0B cell (u 154, v 28) is the real ▼ and must stay
        // non-blank. The `0xFA 0x3B` cell (u 326, v 238), which the ja-JP
        // table uses as the blank lead-in of item 0x54's name, must stay
        // blank. (Byte-identity already implies both; assert the premises so a
        // future sheet change is noticed.)
        let shaded = |u: u32, v: u32| {
            (v..v + GLYPH_HEIGHT as u32)
                .flat_map(|y| (u..u + 14).map(move |x| (x, y)))
                .filter(|&(x, y)| font.texture.indices[(y * font.texture.width + x) as usize] != 0)
                .count()
        };
        assert!(shaded(154, 28) > 0, "the sheet's 0x0B arrow cell is blank");
        assert_eq!(shaded(326, 238), 0, "the sheet's 0xFA 0x3B cell is inked");
    }

    /// HD glyphs over a `frame`-sized page from a 4x image whose texels
    /// show (alpha 255) where `shows(x, y)` holds.
    fn hd_glyphs(frame: [u32; 2], shows: impl Fn(u32, u32) -> bool) -> HdGlyphs {
        let [width, height] = frame.map(|v| v * 4);
        let rgba = (0..width * height)
            .flat_map(|i| {
                let alpha = if shows(i % width, i / width) { 255 } else { 0 };
                [255, 255, 255, alpha]
            })
            .collect();
        HdGlyphs::new(Arc::new(Replacement {
            image: crate::state::Image {
                width,
                height,
                rgba,
            },
            frame,
        }))
    }

    #[test]
    fn hd_coverage_marks_every_source_texel_any_hd_texel_shows_over() {
        let hd = hd_glyphs([4, 2], |x, y| (x, y) == (5, 3) || (x, y) == (15, 7));
        assert_eq!(hd.coverage.indices, [0, 1, 0, 0, 0, 0, 0, 1]);
        assert_eq!(hd.coverage.palettes[1], [255; 4]);
    }

    #[test]
    fn hd_glyphs_skip_the_japanese_hiragana_block() {
        use crate::charset::Script;
        let hd = hd_glyphs([256, 256], |_, _| true);
        let cell = |column: i32, row: i32| [column * 14, row * GLYPH_HEIGHT, 14, GLYPH_HEIGHT];
        assert!(hd.covers(cell(0, 6), 14, Script::Japanese));
        assert!(!hd.covers(cell(0, 7), 14, Script::Japanese));
        assert!(!hd.covers(cell(17, 10), 14, Script::Japanese));
        assert!(!hd.covers(cell(2, 11), 14, Script::Japanese));
        assert!(hd.covers(cell(3, 11), 14, Script::Japanese));
        assert!(hd.covers(cell(0, 7), 14, Script::Latin));
        // Cells past the page draw from the sheet.
        assert!(!hd.covers(cell(18, 0), 14, Script::Japanese));
        assert!(!hd.covers([250, 0, 14, GLYPH_HEIGHT], 14, Script::Latin));
    }

    #[test]
    fn a_recorded_frame_draws_covered_glyphs_as_hd_items() {
        let probe = Font::new(sheet_with_ink(&[]), FontDef::japanese());
        let glyph = steps(b"\x20", probe.metrics)[0];
        let mut font = Font::new(
            sheet_with_ink(&[(glyph.u, glyph.v, 0, 13)]),
            FontDef::japanese(),
        );
        font.hd = Some(hd_glyphs([256, 256], |_, _| true));
        let glyph = font.glyphs(false, b"\x20").next().unwrap();
        assert!(glyph.visible());

        let tint = Tint::Rgb(255, 128, 0);
        let mut plain = Framebuffer::new();
        font.draw_text(&mut plain, 10, 20, tint, 0, b"\x20", false);
        assert!(plain.list().is_none());

        let mut framebuffer = Framebuffer::new();
        framebuffer.record();
        font.draw_text(&mut framebuffer, 10, 20, tint, 0, b"\x20", false);
        let items = &framebuffer.list().unwrap().items;
        assert_eq!(items.len(), 1);
        assert!(matches!(items[0].kind, crate::draw2d::Kind::Art(_)));
        let [u, v, w, h] = [glyph.u, glyph.v, glyph.width, glyph.height].map(|v| v as f32);
        assert_eq!(items[0].rect, [10.0, 20.0, 10.0 + w, 20.0 + h]);
        assert_eq!(
            items[0].uv,
            [u / 256.0, v / 256.0, (u + w) / 256.0, (v + h) / 256.0]
        );
        let scale = f32::from(crate::render::brightness_scale(0)) / 255.0;
        assert_eq!(
            items[0].colour,
            [1.0 * scale, 128.0 / 255.0 * scale, 0.0, 1.0]
        );
    }
}
