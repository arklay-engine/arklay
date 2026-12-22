//! The status task's work block (`St`, `0x691F60`): one block for every
//! screen the task shows (the status screen, the item box, the get-item
//! window with its file reader, the map key's map and a script's), so what
//! one leaves is there until the next writes it. `Status`'s start clears it,
//! and a new game the bytes to `+7` (`0x5018B0`).

use super::{
    COMMAND_COMBINE, COMMAND_USE, ItemPage, PAGE_FILE, PAGE_ITEMS, PAGE_MAP, PAGE_TABS,
    SUB_COMMAND, SUB_GRID, SUB_MENU,
};

/// The block's bytes that the oracle's `gi` and `ib` hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StatusWork {
    /// `+1`: the screen's page, or its routine: 0 sets the fade out and 1
    /// waits for it, whichever screen it is.
    pub routine: u8,
    /// `+2`, the page's sub.
    pub sub: u8,
    /// `+3`, `+4`, `+5`: each page's counts and steps.
    pub count: u8,
    pub step: u8,
    pub step_count: u8,
    /// `+0xC`, `+0xD`, `+0xF`: the slot, target and command cursors.
    pub cursor: u8,
    pub target: u8,
    pub command_cursor: u8,
    /// `+0x16`: 1 while the page lets START close the screen.
    pub gate: u8,
    /// `+0x24`, `+0x25`: the item box's top row and its scroll.
    pub top: u8,
    pub scroll: i8,
    /// `+0x62`, the condition panel's mode.
    pub panel: u8,
    /// `0x692FBE`, the pulse of the box's chosen row.
    pub pulse: i16,
}

impl StatusWork {
    /// `Status`'s start (`0x501BD0`), for every screen: the bytes from `+0`
    /// to `+7` and the slot cursors cleared and the START gate raised, after
    /// `St_init_disp_cursol1` (`0x4FE710`) and `St_init_disp_ECG`
    /// (`0x4FF9D0`) have cleared the command cursor and the panel's mode.
    /// The item box's rows stay.
    pub fn start(&mut self) {
        *self = Self {
            gate: 1,
            top: self.top,
            scroll: self.scroll,
            pulse: self.pulse,
            ..Self::default()
        };
    }

    /// The close's first routine sets the fade out and goes on to the one
    /// that waits for it (`St_fade_out_set`, `0x502130`).
    pub fn step_close(&mut self) {
        if self.routine == 0 {
            self.routine = 1;
        }
    }

    /// The bytes `St_main00`'s page left after a tick that `ran` the page,
    /// sub and command it started on.
    pub fn set_page(&mut self, page: &ItemPage, ran: (u8, u8, u8)) {
        self.routine = page.page;
        self.sub = page.sub;
        self.count = page.command;
        self.step = page.step;
        self.step_count = page.count;
        self.cursor = page.cursor;
        self.target = page.target;
        self.command_cursor = page.command_cursor;
        self.panel = page.panel.mode;
        match ran {
            (PAGE_TABS, ..) | (PAGE_ITEMS, SUB_GRID | SUB_MENU, _) => self.gate = 1,
            (PAGE_MAP | PAGE_FILE, ..)
            | (PAGE_ITEMS, SUB_COMMAND, COMMAND_COMBINE..=COMMAND_USE) => self.gate = 0,
            _ => {}
        }
    }

    /// The trace's `ip`, the end of the oracle's `gi`: `+2` to `+5`, the
    /// three cursors and the panel's mode.
    pub fn items_trace(&self) -> String {
        format!(
            "{},{},{},{},{},{},{},{}",
            self.sub,
            self.count,
            self.step,
            self.step_count,
            self.cursor,
            self.target,
            self.command_cursor,
            self.panel
        )
    }

    /// The end of the oracle's `ib`.
    pub fn box_trace(&self) -> String {
        format!(
            "{},{},{},{},{},{},{},{}",
            self.routine,
            self.sub,
            self.count,
            self.cursor,
            self.gate,
            self.top,
            self.scroll,
            self.pulse
        )
    }
}
