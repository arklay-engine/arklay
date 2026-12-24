//! RE 2's files: what the FILE page's reader (`St_menu0_file`, `0x4F95B0`,
//! subs 6 to 0x12) knows of each file, and its work bytes.
//!
//! The files held are `File_tag_bk` (`0x98EE60`,
//! [`crate::scd2::host::Re2State::files`]): three binders of eight slots.

use crate::scd2::host::{FILE_SLOTS, NO_FILE};

/// The files the game has (`file_data`, `0x53E150`).
pub const FILES: usize = 25;

/// `file_data` (`0x53E150`), four bytes a file: the last page's index and
/// the height in rows of the file's picture. These are the English files'
/// counts, which Classic REbirth's `ddraw.dll` holds (file offset
/// `0x2C6828`) in place of the executable's own (the Japanese files'
/// shorter ones): the original's runs read file 1's six pages and file 3's
/// three (`status_file_reader`).
pub const FILE_DATA: [(u16, u16); FILES] = [
    (5, 0x70),
    (5, 0x50),
    (1, 0x50),
    (2, 0x50),
    (9, 0x50),
    (9, 0x50),
    (9, 0x50),
    (6, 0x70),
    (4, 0x70),
    (4, 0x50),
    (1, 0x80),
    (2, 0x90),
    (3, 0x90),
    (2, 0x90),
    (3, 0x70),
    (8, 0x50),
    (6, 0x50),
    (9, 0x50),
    (5, 0x50),
    (1, 0x90),
    (6, 0x50),
    (5, 0x50),
    (4, 0x60),
    (15, 0x50),
    (18, 0x50),
];

/// `st_mv` (`0x53DA1C`): the page slide's steps, indexed by the slide's
/// tick (1 to 11) on the way out and by 11 minus it on the way in.
pub const ST_MV: [u8; 12] = [1, 2, 4, 6, 8, 10, 16, 32, 48, 64, 96, 112];

/// File `file`'s last page in the table (`file_data`'s `+0`). EASY's hint
/// files change theirs ([`FileWork::pages_last`]).
pub fn pages_last(file: u8) -> u16 {
    FILE_DATA.get(usize::from(file)).map_or(0, |data| data.0)
}

/// EASY's hint files: Leon's (Hint Files 1) and Claire's (Hint Files 2).
pub const HINT_FILES: [u8; 2] = [0x17, 0x18];

/// `St_init00`'s (`0x4F7CD0`) ladders for the hint files' last page, Leon's
/// and Claire's: `(bank, flag, pages_last)`, tested in order, the last set
/// flag winning, over a start of 1. The banks are `fg_scenario` (3),
/// `fg_common` (4), `fg_map` (9) and `fg_item_2` (34; arklay's item
/// pick-ups don't write that bank yet, so only a script or `--flag 34:...`
/// reaches its step).
const HINT_LADDERS: [&[(u8, u8, u16)]; 2] = [
    &[
        (4, 0x0F, 2),
        (9, 0x40, 3),
        (9, 0x3C, 4),
        (9, 0x4F, 5),
        (9, 0x5A, 6),
        (9, 0x69, 7),
        (34, 0x2B, 8),
        (3, 0x24, 9),
        (9, 0x7B, 10),
    ],
    &[
        (4, 0x0F, 2),
        (4, 0x00, 3),
        (9, 0x40, 4),
        (9, 0x4F, 5),
        (9, 0x5A, 6),
        (9, 0x69, 7),
        (34, 0x2B, 8),
        (3, 0x43, 10),
        (9, 0x7B, 11),
    ],
];

/// The last page `St_init00` gives character `character`'s hint file (0
/// Leon, 1 Claire) from the flags `flag(bank, index)` reads.
pub fn hint_pages_last(character: u8, flag: impl Fn(u8, u8) -> bool) -> u16 {
    HINT_LADDERS[usize::from(character & 1)]
        .iter()
        .filter(|&&(bank, index, _)| flag(bank, index))
        .last()
        .map_or(1, |&(_, _, pages)| pages)
}

/// The height of file `file`'s picture in rows (`file_data`'s `+2`).
pub fn height(file: u8) -> u16 {
    FILE_DATA.get(usize::from(file)).map_or(0, |data| data.1)
}

/// The file in `binder`'s slot `slot`, [`NO_FILE`] for none.
pub fn file_at(files: &[u8; FILE_SLOTS], binder: u8, slot: i8) -> u8 {
    let index = usize::from(binder) * 8 + slot.clamp(0, 7) as usize;
    files.get(index).copied().unwrap_or(NO_FILE)
}

/// `move_file_tag` (`0x4FA1D0`): move the slot up (`up`) or down to the
/// binder's next file, wrapping between 0 and 7 over the empty slots. In a
/// binder holding no file the slot stays as it was.
pub fn move_file_tag(files: &[u8; FILE_SLOTS], binder: u8, slot: &mut i8, up: bool) {
    let base = usize::from(binder) * 8;
    let Some(binder_files) = files.get(base..base + 8) else {
        return;
    };
    if binder_files.iter().all(|&file| file == NO_FILE) {
        return;
    }
    loop {
        *slot = if up {
            if *slot <= 0 { 7 } else { *slot - 1 }
        } else if *slot >= 7 {
            0
        } else {
            *slot + 1
        };
        if binder_files[*slot as usize] != NO_FILE {
            return;
        }
    }
}

/// The status screen's blink (`0x691F88`, its way at `0x691F89`): one pair
/// of bytes the item cursor's pulse (`St_disp_cursol0`, `0x4FE5F0`), MAP's
/// marker (`St_menu0_map`'s sub 3) and the file reader's arrows
/// (`St_menu0_file`'s sub 0xD) share, each stepping it its own way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blink {
    pub level: u8,
    /// The way (`0x691F89`): rising when false.
    pub falling: bool,
}

impl Blink {
    /// `St_init_disp_cursol0` (`0x4FE540`), as each opening of the screen
    /// (`Status`) leaves it.
    pub const OPEN: Self = Self {
        level: 0x32,
        falling: false,
    };
    /// What the reader's subs 0xE and 0xF to 0x12 and MAP's sub 4 set.
    pub const RESET: Self = Self {
        level: 2,
        falling: false,
    };
    /// The level the item cursor holds off the grid (`St_disp_cursol0`).
    pub const HELD: u8 = 0x3C;

    /// One step: rising by `step`, turning once past `high`; falling by
    /// `step`, turning once under `low`. The turn's tick still moves the
    /// old way.
    fn step(&mut self, step: u8, high: u8, low: u8) {
        if self.falling {
            if self.level < low {
                self.falling = false;
            }
            self.level = self.level.wrapping_sub(step);
        } else {
            if self.level > high {
                self.falling = true;
            }
            self.level = self.level.wrapping_add(step);
        }
    }

    /// The item cursor's pulse (`St_disp_cursol0`): by 3, past 0x78, under
    /// 0x32.
    pub fn step_cursor(&mut self) {
        self.step(3, 0x78, 0x32);
    }

    /// `St_disp_cursol0`: the pulse with the cursor in the inventory, and the
    /// held level off it.
    pub fn draw_cursor(&mut self, in_inventory: bool) {
        if in_inventory {
            self.step_cursor();
        } else {
            self.level = Self::HELD;
        }
    }

    /// MAP's marker (`0x4FA240`'s sub 3): by 2, past 0x50, under 10.
    pub fn step_map(&mut self) {
        self.step(2, 0x50, 10);
    }

    /// The reader's arrows (`0x4F95B0`'s sub 0xD): by 2, past 0x32, under
    /// 10.
    pub fn step_reader(&mut self) {
        self.step(2, 0x32, 10);
    }
}

/// The FILE page's work bytes (`0x691F60`'s block) that persist across the
/// screen's openings, as `Status` leaves them alone, and the draw state the
/// binders' opening keeps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileWork {
    /// The binder in front (`0x691F71`), 0 to 2.
    pub binder: u8,
    /// The slot in the binder (`0x691F72`), 0 to 7.
    pub slot: i8,
    /// The page of the file being read (`0x691F73`).
    pub page: u8,
    /// The page whose chunk texture 0x1D holds: `page` as it was on the
    /// file's open or on a turn's last slide tick, where the original
    /// reloads it. A turn moves `page` on its press tick, so the page that
    /// slides out is still the old one.
    pub shown_page: u8,
    pub blink: Blink,
    /// The floor the MAP page shows (`0x691F7A`): the player's from each
    /// time the page loads, then where up and down take it. The scripts'
    /// map sets it too.
    pub map_floor: u8,
    /// The binders' zoom (`0x691F8E`).
    pub zoom: i16,
    /// The zoom `ST_Om_trans` (`0x500470`) last moved the eye by (it writes
    /// the eye's height after building the view, so a view lags the zoom
    /// by a tick), and the zoom the last view was built with.
    pub eye_zoom: i16,
    pub view_zoom: i16,
    /// The binders' own turn about y on top of their rest (`Cdir_y` from
    /// 0xC00): `0x500560` adds 0x26 a draw in sub 8 and takes it off in
    /// sub 9.
    pub spin: i16,
    /// The carousel's turn (`0x691F90`).
    pub turn: i16,
    /// The page's x (`0x691FBC`).
    pub x: i16,
    /// The hint files' last pages, Leon's and Claire's (`file_data`'s `+0`
    /// for files 0x17 and 0x18): the table's until a new game on EASY sets
    /// them to 1 (`Stage_init_item`) and `St_init00` grows them from flags.
    /// The original keeps them in the executable's data, not in a save.
    pub hint_pages: [u16; 2],
    /// How many frames `St_disp_file` (`0x500270`) has drawn the page on
    /// since the file's sprites were set up (`St_init_disp_file`), this
    /// tick's included. Each draw buffer's first draws a tall picture as it
    /// was set up, 0x10 rows higher; see [`page_draw`].
    pub page_draws: u8,
}

impl Default for FileWork {
    fn default() -> Self {
        Self {
            binder: 0,
            slot: 0,
            page: 0,
            shown_page: 0,
            // The work block is clear until the screen first opens.
            blink: Blink {
                level: 0,
                falling: false,
            },
            map_floor: 0,
            zoom: 0,
            eye_zoom: 0,
            view_zoom: 0,
            spin: 0,
            turn: 0,
            x: 0,
            hint_pages: HINT_FILES.map(pages_last),
            page_draws: 0,
        }
    }
}

impl FileWork {
    /// File `file`'s last page (`file_data`'s `+0`), the hint files' as
    /// [`Self::hint_pages`] has them.
    pub fn pages_last(&self, file: u8) -> u16 {
        match HINT_FILES.iter().position(|&hint| hint == file) {
            Some(index) => self.hint_pages[index],
            None => pages_last(file),
        }
    }

    /// The oracle's `fl` field: the binder, slot, page, the blink's level
    /// and way, the zoom, the carousel's turn and the page's x, then the 24
    /// bytes of `File_tag_bk` in hex.
    pub fn trace(&self, files: &[u8; FILE_SLOTS]) -> String {
        let mut text = format!(
            "{},{},{},{},{},{},{},{}/",
            self.binder,
            self.slot,
            self.page,
            self.blink.level,
            u8::from(self.blink.falling),
            self.zoom,
            self.turn,
            self.x
        );
        for file in files {
            text.push_str(&format!("{file:02x}"));
        }
        text
    }
}

/// The page's y (`0x691FBE`).
pub const PAGE_Y: i16 = 0x1E;
/// Where the file's picture is drawn.
pub const PICTURE_X: i16 = 100;
pub const PICTURE_Y: i16 = 0x3C;
/// The draws a tall picture keeps its set-up height for: one per draw
/// buffer.
const TALL_FIRST_DRAWS: u8 = 2;
/// The arrows' and the end marker's y.
const ARROW_Y: i16 = 0x6E;
/// The status sheets the arrows (texture 0x14) and the end marker (0x19)
/// are on, counted from the first (0x12).
pub const SHEET_ARROWS: u8 = 2;
pub const SHEET_MARKER: u8 = 7;
/// `AddSprt`'s unmodulated colour.
pub const BRIGHT: u8 = 0x80;

/// What a page sprite is drawn from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageTexture {
    /// A chunk of the file (`ui/status/file<nn>_<k>.tim`): 1 the picture, `2
    /// + page` a page.
    Chunk(u8),
    /// A status sheet (`st<n>_jp_<k>`), counted from texture 0x12.
    Sheet(u8),
}

/// One sprite of a page's draw, at 320 × 240.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PageSprite {
    pub texture: PageTexture,
    pub u: u16,
    pub v: u16,
    pub w: u16,
    pub h: u16,
    pub x: i16,
    pub y: i16,
    /// `AddSprt`'s colour: 0x80 draws the texels as they are, less dims
    /// them (`rgb / 0x80`).
    pub colour: u8,
}

/// Which of the page's sprites over the page show: the right arrow or the
/// end marker (on the last page), whether the marker is lit, and the left
/// arrow (from page 1). `dim_way` is the reader's rule that a right arrow
/// outside sub 0xD dims on the blink's rising way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PageLit {
    pub right: bool,
    pub lit: bool,
    pub left: bool,
    pub dim_way: bool,
    /// The draw is `St_disp_file`'s, whose tall branch moves the picture by
    /// the height it reads ([`page_draw`]); `St_disp_file2` keeps it in
    /// place.
    pub raises_tall: bool,
}

impl PageLit {
    /// The reader's `St_disp_file` (`0x500270`) by the sub its tick left:
    /// the right arrow or the marker in 0xD and 0xE, lit in 0xE, the left
    /// arrow in 0xD. `St_init02`'s fade draws with this rule and the get-item
    /// window's sub 0, so with neither.
    pub fn reader(sub: u8) -> Self {
        Self {
            right: matches!(sub, super::FILE_PAGE | super::FILE_END),
            lit: sub == super::FILE_END,
            left: sub == super::FILE_PAGE,
            dim_way: sub != super::FILE_PAGE,
            raises_tall: true,
        }
    }

    /// The pick-up's `St_disp_file2` (`0x4FDAC0`) by `St_get_file`'s sub:
    /// the right arrow or the marker in subs 0 and 1, lit in 1, the left
    /// arrow in 0, both arrows always bright.
    pub fn pickup(sub: u8) -> Self {
        Self {
            right: sub < 2,
            lit: sub == 1,
            left: sub == 0,
            dim_way: false,
            raises_tall: false,
        }
    }
}

/// A file page's draw (`St_disp_file`, `0x500270`, and `St_disp_file2`,
/// `0x4FDAC0`), in paint order: the picture behind (ordering-table entry
/// 0xF), the page (0xA), then the right arrow or the end marker and the
/// left arrow (6). The page is the chunk of [`FileWork::shown_page`] at the
/// page's x; the picture is the bottom `height` rows of chunk 1. The arrows
/// sit by the blink's way (`0x691F89`); the marker is dim (0x30) unless lit.
///
/// A tall picture (a height `H` of 0x80 or more) is chunk 1's 0x80 rows.
/// `St_disp_file` reads `H` from the draw buffer's copy of the sprite and
/// places the picture at `0xBC - H`, then leaves the copy at 0x80, so the
/// first frame on each of the two buffers (the first two draws) puts it
/// `H - 0x80` rows above its place and the later ones at its place. The
/// same branch's chunk-0 sprite has the height `0x80 - H`, negative for
/// 0x90, and draws nothing (`status_file_easy`'s frames). `St_disp_file2`
/// always puts it at its place.
pub fn page_draw(work: &FileWork, file: u8, lit: PageLit) -> Vec<PageSprite> {
    let h = height(file);
    let mut sprites = Vec::with_capacity(4);
    let (v, rows) = if h < 0x80 { (0x80 - h, h) } else { (0, 0x80) };
    let raised = h >= 0x80 && lit.raises_tall && work.page_draws <= TALL_FIRST_DRAWS;
    let picture_y = if raised {
        PICTURE_Y + 0x80 - h as i16
    } else {
        PICTURE_Y
    };
    sprites.push(PageSprite {
        texture: PageTexture::Chunk(1),
        u: 0,
        v,
        w: 0x80,
        h: rows,
        x: PICTURE_X,
        y: picture_y,
        colour: BRIGHT,
    });
    sprites.push(PageSprite {
        texture: PageTexture::Chunk(2 + work.shown_page),
        u: 0,
        v: 0,
        w: 0x100,
        h: 0x100u16.saturating_sub(h),
        x: work.x,
        y: PAGE_Y,
        colour: BRIGHT,
    });
    let way = i16::from(work.blink.falling);
    if lit.right {
        let sprite = if u16::from(work.page) == work.pages_last(file) {
            PageSprite {
                texture: PageTexture::Sheet(SHEET_MARKER),
                u: 0,
                v: 0x20,
                w: 0x2A,
                h: 0xE,
                x: 0x118,
                y: ARROW_Y,
                colour: if lit.lit { BRIGHT } else { 0x30 },
            }
        } else {
            PageSprite {
                texture: PageTexture::Sheet(SHEET_ARROWS),
                u: 0x2A,
                v: 0x18,
                w: 0xC,
                h: 0xD,
                x: (way + 0x5E) * 3,
                y: ARROW_Y,
                colour: if lit.dim_way && way == 0 {
                    0x40
                } else {
                    BRIGHT
                },
            }
        };
        sprites.push(sprite);
    }
    if lit.left && work.page > 0 {
        sprites.push(PageSprite {
            texture: PageTexture::Sheet(SHEET_ARROWS),
            u: 0x1C,
            v: 0x18,
            w: 0xC,
            h: 0xD,
            x: (4 - way) * 3,
            y: ARROW_Y,
            colour: BRIGHT,
        });
    }
    sprites
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::status2::{FILE_END, FILE_NEXT_OUT, FILE_PAGE};

    /// `St_init00`'s ladders: 1 with no flag, the last set flag winning, and
    /// Claire's skipping 9.
    #[test]
    fn the_hint_file_grows_with_its_flags() {
        let none = |_: u8, _: u8| false;
        assert_eq!(hint_pages_last(0, none), 1);
        assert_eq!(hint_pages_last(1, none), 1);
        let set = |flags: &'static [(u8, u8)]| move |bank, index| flags.contains(&(bank, index));
        assert_eq!(hint_pages_last(0, set(&[(4, 0x0F)])), 2);
        assert_eq!(hint_pages_last(0, set(&[(4, 0x0F), (9, 0x7B)])), 10);
        // A later rung without the earlier ones still wins.
        assert_eq!(hint_pages_last(0, set(&[(9, 0x4F)])), 5);
        assert_eq!(hint_pages_last(1, set(&[(4, 0x0F), (9, 0x40)])), 4);
        assert_eq!(hint_pages_last(1, set(&[(3, 0x43)])), 10);
        assert_eq!(hint_pages_last(1, set(&[(9, 0x7B)])), 11);
    }

    #[test]
    fn the_hint_files_last_pages_are_the_works() {
        let mut work = FileWork::default();
        assert_eq!(work.pages_last(0x17), pages_last(0x17));
        work.hint_pages = [3, 7];
        assert_eq!(work.pages_last(0x17), 3);
        assert_eq!(work.pages_last(0x18), 7);
        assert_eq!(work.pages_last(1), 5);
    }

    /// A tall picture's first two `St_disp_file` draws put it at `0xBC -
    /// H`, 0x10 rows up for the developed films; the later ones, and every
    /// `St_disp_file2` draw, at its place.
    #[test]
    fn a_tall_picture_draws_its_first_frame_per_buffer_higher() {
        let picture_y = |draws: u8, lit: PageLit| {
            let work = FileWork {
                page_draws: draws,
                ..work(0, false)
            };
            page_draw(&work, 0x0B, lit)[0].y
        };
        let reader = PageLit::reader(FILE_PAGE);
        assert_eq!(picture_y(1, reader), 0x2C);
        assert_eq!(picture_y(2, reader), 0x2C);
        assert_eq!(picture_y(3, reader), PICTURE_Y);
        assert_eq!(picture_y(1, PageLit::pickup(0)), PICTURE_Y);
        // A picture under 0x80 rows never moves.
        let work = FileWork {
            page_draws: 1,
            ..work(0, false)
        };
        assert_eq!(page_draw(&work, 1, reader)[0].y, PICTURE_Y);
    }

    fn work(page: u8, falling: bool) -> FileWork {
        FileWork {
            page,
            shown_page: page,
            x: 0x19,
            blink: Blink { level: 20, falling },
            ..FileWork::default()
        }
    }

    fn sprite(
        texture: PageTexture,
        uv: (u16, u16),
        wh: (u16, u16),
        xy: (i16, i16),
        colour: u8,
    ) -> PageSprite {
        PageSprite {
            texture,
            u: uv.0,
            v: uv.1,
            w: wh.0,
            h: wh.1,
            x: xy.0,
            y: xy.1,
            colour,
        }
    }

    #[test]
    fn the_readers_first_page_has_its_right_arrow() {
        let sprites = page_draw(&work(0, false), 1, PageLit::reader(FILE_PAGE));
        assert_eq!(
            sprites,
            [
                sprite(PageTexture::Chunk(1), (0, 48), (128, 80), (100, 60), 0x80),
                sprite(PageTexture::Chunk(2), (0, 0), (256, 176), (25, 30), 0x80),
                sprite(
                    PageTexture::Sheet(SHEET_ARROWS),
                    (0x2A, 0x18),
                    (12, 13),
                    (282, 110),
                    0x80
                ),
            ]
        );
    }

    #[test]
    fn the_readers_last_page_has_the_end_marker() {
        // File 1's last page is 5 (Classic REbirth's table).
        let sprites = page_draw(&work(5, false), 1, PageLit::reader(FILE_PAGE));
        let marker = sprite(
            PageTexture::Sheet(SHEET_MARKER),
            (0, 0x20),
            (0x2A, 0xE),
            (280, 110),
            0x30,
        );
        assert_eq!(sprites[2], marker);
        assert_eq!(sprites[3].texture, PageTexture::Sheet(SHEET_ARROWS));
        let sprites = page_draw(&work(5, false), 1, PageLit::reader(FILE_END));
        assert_eq!(
            sprites[2],
            PageSprite {
                colour: 0x80,
                ..marker
            }
        );
        assert_eq!(sprites.len(), 3, "no left arrow in 0xE");
    }

    #[test]
    fn the_arrows_move_with_the_blinks_way() {
        let sprites = page_draw(&work(2, true), 1, PageLit::reader(FILE_PAGE));
        assert_eq!((sprites[2].x, sprites[3].x), (285, 9));
        assert_eq!(sprites[3].u, 0x1C);
    }

    #[test]
    fn a_turn_draws_the_shown_page_only() {
        let mut work = work(1, false);
        work.shown_page = 0;
        let sprites = page_draw(&work, 1, PageLit::reader(FILE_NEXT_OUT));
        assert_eq!(sprites.len(), 2);
        assert_eq!(sprites[1].texture, PageTexture::Chunk(2));
    }
}
