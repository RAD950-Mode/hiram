//! Ferrite XL's (`ui-rt950xl`) numbers for the screens whose drawing differs from the other UIs' only in them (ui/UI-LAYERS.md):
//! one module per screen, each the same names in every UI's file. Shared code reads them as
//! `crate::screens::geometry::<screen>::NAME`.


/// screens/permit.rs
pub(crate) mod permit {
    #[allow(unused_imports)]
    use crate::screens::permit::*;
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// The first row's top and each row's height (the 16 px rows 22 px).
    pub(crate) const ROW_Y: i32 = 88;
    pub(crate) const ROW_H: i32 = 22;
    /// The text lines: the state (y, bottom, baseline), the column heads, the total, the note under it. The state and
    /// the total on two lines ("On: plays at each PTT key-up", "160 ms of 500, then the mic": 280 and 270 px).
    pub(crate) const STATE_Y: (i32, i32, i32) = (w::SBAR_H + 2, w::SBAR_H + 24, w::SBAR_H + 20);
    pub(crate) const HEAD_Y: (i32, i32, i32) = (65, 86, 82);
    pub(crate) const TOTAL_Y: (i32, i32, i32) = (222, 242, 238);
    /// The state's and the total's lines.
    pub(crate) const STATE_LINES: i32 = 2;
    pub(crate) const TOTAL_LINES: i32 = 2;
    pub(crate) const NOTE: bool = true;
    /// A row's text baseline below its top.
    pub(crate) const ROW_BASE: i32 = 17;
    /// A row's field height.
    pub(crate) const ROW_FH: i32 = ROW_H - 2;
}

/// screens/forms.rs
pub(crate) mod forms {
    #[allow(unused_imports)]
    use crate::screens::forms::*;
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// The rows a wrapped line or a picker's row keeps under its baseline for the descenders where it is shorter than
    /// the font's own line (the 16 px text's need it), and the last row a picker's middle cell leaves to its bar.
    pub(crate) const UNDER: i32 = 3;
    /// The mark under a letter a key can still change, under the descenders: down from the baseline.
    pub(crate) const TAP_DY: i32 = 4;
    /// From a keypad key's name to what it types.
    pub(crate) const LEGEND_GAP: i32 = 8;
    pub(crate) const PICK_CUT: i32 = 0;

    // (the editor head is XL's own drawing, ui/rt950xl/forms.rs)

    /// A field's value line one row higher in 16 px text.
    pub(crate) const VALUE_UP: i32 = 1;

    /// The keypad's columns: 3 x 4 on the portrait screen, 4 x 3 on the landscape one.
    pub(crate) const KEY_COLS: i32 = 3;

    /// The keypad's keys in drawing order, row by row.
    pub(crate) const KEY_ORDER: [u8; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 0, 11];
}

/// screens/qmenu.rs
pub(crate) mod qmenu {
    #[allow(unused_imports)]
    use crate::screens::qmenu::*;
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// The box's left edge (it is centred).
    pub(crate) const BOX_X: i32 = 8;
    pub(crate) const NAME_X: i32 = BOX.0 + 68;
    /// The state's width: "auto" (GPS-1) the widest.
    pub(crate) const VAL_W: i32 = 42;
}

/// screens/table.rs
pub(crate) mod table {
    #[allow(unused_imports)]
    use crate::screens::table::*;
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// Rows a scrolled table keeps below the selected one: one, as on the landscape screen (its two-line rows
    /// make a page's last row a short one).
    pub(crate) const SCROLL_AHEAD: usize = 1;

    /// A wrapping row put on one line to keep a table above the hint bar (DISP-31, ferrite#575): drawn at the table's
    /// row height (true) or `ONE_LINE_H` (false). Here: `ONE_LINE_H`, as a table of self-sized rows has no height.
    pub(crate) const ONE_LINE_AT_ROW_H: bool = false;

    /// A one-line row's height in a wrapping table: 20 px: the 16 px text's one-line row (a table of self-sized rows has no row height).
    pub(crate) const ONE_LINE_H: i32 = 20;
}

/// screens/layouts.rs
pub(crate) mod layouts {
    #[allow(unused_imports)]
    use crate::screens::layouts::*;
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// The S reading's width at the right of the single layout's meter scale ("+60" in Ferrite Large's text).
    pub(crate) const S_SW: i32 = 32;
}

/// screens/lists.rs
pub(crate) mod lists {
    #[allow(unused_imports)]
    use crate::screens::lists::*;
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// Rows start under the header's line (Ferrite Large's header is 25 rows, for its bigger text).
    pub(crate) const LIST_Y: i32 = HEAD_Y + 25;
    /// Two-line rows: the 16 px lines, 42 px, five on a page.
    pub(crate) const ROW2_H: i32 = 42;
    /// Compact two-line rows ([`Row2::compact`]): Ferrite XL's text is never under 16 px, so its compact rows are its
    /// normal ones.
    pub(crate) const ROW2C_H: i32 = ROW2_H;
    /// One-line rows: 25 px; seven on a page above a help box of three lines, nine without one.
    pub(crate) const ROW1_H: i32 = 25;
    /// The tag column: wide enough for "iGate", "Pager" and "Selcall".
    pub(crate) const TAG_W: i32 = 62;

    /// A two-line row's metrics, normal and compact ([`crate::screens::lists::Row2`]).
    pub(crate) static GEO: [Geo; 2] = // the 16 px lines: the tag's box 20 rows round the first line's capitals, the second line 20 px under it
        [
            Geo { h: ROW2_H, tag: (3, 20, 18, 4, 22), arrow: 12, base: 18, rows: (1, 23), sub: (37, 23) },
            Geo { h: ROW2C_H, tag: (3, 20, 18, 4, 22), arrow: 12, base: 18, rows: (1, 23), sub: (37, 23) },
        ];
}

/// screens/zones.rs
pub(crate) mod zones {
    #[cfg_attr(not(test), allow(dead_code))] // (the zones tests read it)
    pub(crate) const PV_R: i32 = W - 8;
    /// The preview's footer line, down to the hint bar.
    const PV_FOOT_H: i32 = 30;
    #[allow(unused_imports)]
    use crate::screens::zones::*;
    use crate::screens::lists::LIST_Y;
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// A chip in a list row: down from the row's top, and its height.
    pub(crate) const CHIP_BOX: (i32, i32) = (2, 17);

    /// The list's rows: seven of 22 px in the 16 px text, the preview under them.
    pub(crate) const ZROWS: u16 = ((w::HINT_Y - PV_FOOT_H - PV_ROWS as i32 * PV_ROW_H - PV_HEAD_H - LIST_Y) / ZH) as u16;
    /// The list's row height and width.
    pub(crate) const ZH: i32 = 22;
    pub(crate) const ZW: i32 = W;
    /// The preview's column: x from PV_X, its text from PV_X + 8 to PV_R.
    #[cfg_attr(not(test), allow(dead_code))] // (the zones tests read it)
    pub(crate) const PV_X: i32 = 0;
    /// The preview panel: from under the list to the hint bar.
    pub(crate) const PV_Y: i32 = LIST_Y + ZROWS as i32 * ZH;
    /// Two previewed channels, a 22 px line each.
    pub(crate) const PV_ROWS: usize = 2;
    pub(crate) const PV_ROW_H: i32 = 22;
}

/// screens/status.rs
pub(crate) mod status {
    #[allow(unused_imports)]
    use crate::screens::status::*;
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// The status page's row height as its scrolling counts it: its 16 px rows are 20 px, 38 where a value takes a
    /// second line (`STYLE`), so a page of them still ends above the hint bar.
    pub(crate) const ROW_H: i16 = 25;

    /// The rows' style: the value against the right, its rest on a second line where it is longer than the room
    /// beside its label ("A: 146.000, B: 446.000").
    pub(crate) const STYLE: w::KvStyle = w::KvStyle { wrap: true, ..w::KV_STATUS };

    /// The supply's warning levels without their words (the 16 px row: "11.7 / 10.6 V").
    pub(crate) const SHORT_LEVELS: bool = false;
}

/// screens/dtmf.rs
pub(crate) mod dtmf {
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// The dialer's typed digits' box top, the line naming the slot it sends on (top, and its lines), the help box's
    /// height above the hint bar.
    pub(crate) const BOX_Y: i32 = w::SBAR_H + 31;
    pub(crate) const SLOT_Y: i32 = w::SBAR_H + 97;
    pub(crate) const SLOT_LINES: i32 = 2;
    pub(crate) const HELP_H: i32 = 68;
    /// The memories' help box (top, height): under their seven rows, three lines down to the hint bar.
    pub(crate) const MEM_HELP: (i32, i32) = (
        crate::screens::lists::LIST_Y + crate::screens::lists::ROWS1 as i32 * crate::screens::geometry::lists::ROW1_H + 4,
        w::HINT_Y - 2 - (crate::screens::lists::LIST_Y + crate::screens::lists::ROWS1 as i32 * crate::screens::geometry::lists::ROW1_H + 4),
    );
}

/// screens/coming.rs
#[cfg(not(target_os = "none"))]
pub(crate) mod coming {
    /// The note under a placeholder's chapter ("Digits follow the menu path"): its lines.
    pub(crate) const NOTE_LINES: i32 = 2;
}

/// screens/qgrid.rs
pub(crate) mod qgrid {
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// A quick page's grid: its columns (the keys move across them), a row's pitch; the heading's top; the help
    /// box's top and height. Two columns for the 16 px labels ("APRS mode"), five rows of 44 px: no room for the
    /// help box under them (as on the RM-08's short screen).
    pub(crate) const COLS: u8 = 2;
    pub(crate) const ROW_H: i32 = 44;
    pub(crate) const HEAD_Y0: i32 = w::SBAR_H;
    pub(crate) const HELP_Y: i32 = 56 + 5 * ROW_H;
    pub(crate) const HELP_H: i32 = 44;
}

/// screens/posentry.rs
pub(crate) mod posentry {
    #[allow(unused_imports)]
    use ferrite_ui::widgets as w;
    /// The help box (top, height): under the five rows, four lines down to the hint bar (the longest note, with its
    /// path).
    pub(crate) const HELP: (i32, i32) = (w::HINT_Y - 2 - 85, 85);
}

/// screens/link.rs
pub(crate) mod link {
    /// The status page's help box (top, height): under the four rows, the note's three lines of the 16 px text.
    pub(crate) const HELP: (i32, i32) = (160, 66);
}

/// screens/autoreply.rs
pub(crate) mod autoreply {
    /// The heading line.
    pub(crate) const HEAD: &[u8] = b"Answers your messages";
    /// The help box (top, height): four lines down to the hint bar (a note's three and its path).
    pub(crate) const HELP: (i32, i32) = (ferrite_ui::widgets::HINT_Y - 2 - 85, 85);
}

/// screens/fox.rs
pub(crate) mod fox {
    // 240 x 320, 16 px text: the bars taller (the hint bar from row 296).
    /// The header row (the slot, its frequency, the peak): top, bottom, baseline; a rule under it.
    pub(crate) const HEAD: (i32, i32, i32) = (24, 46, 41);
    /// The level's band (home's frequency digits): top, height.
    pub(crate) const NUM: (i32, i32) = (50, 56);
    /// The bar's row: top, bottom (the bar in its middle).
    pub(crate) const BAR: (i32, i32) = (108, 130);
    /// The history graph: its top and its base line.
    pub(crate) const GRAPH: (i32, i32) = (138, 264);
    /// The row under the graph (its scale, its length): top, bottom, baseline.
    pub(crate) const FOOT: (i32, i32, i32) = (270, 292, 287);
}

/// screens/map.rs
pub(crate) mod map {
    // 240 x 320, 16 px text: as the RT-950's, the rings smaller for the taller lines (the hint bar from row 296).
    /// The rings' middle and the outer one's radius; the map's top row and right edge (the picked one's name stays in; a
    /// pick on the outer ring, 7 px each way, stays clear of the texts and rules).
    pub(crate) const CX: i32 = 120;
    pub(crate) const CY: i32 = 140;
    pub(crate) const R: i32 = 85;
    pub(crate) const MAP_TOP: i32 = 47;
    pub(crate) const MAP_RIGHT: i32 = 232;
    /// Rules: under the counts, over the lines about the one picked.
    pub(crate) const UPPER_RULE: (i32, i32, i32, i32) = (0, 45, 240, 1);
    pub(crate) const LOWER_RULE: (i32, i32, i32, i32) = (0, 251, 240, 1);
    pub(crate) use ferrite_ui::fonts::BODY_B as NAME_FONT;
    /// The texts, in `screens::map`'s order (counts, channels, farther, next, name, its second line, distance,
    /// direction, age or frequency): x, width (0: not drawn), baseline, right-aligned.
    pub(crate) const TEXT_AT: [(i32, i32, i32, bool); crate::screens::map::TEXTS] = [
        (8, 224, 40, false),
        (0, 0, 0, false),
        (132, 100, 246, true),
        (8, 100, 246, false),
        (8, 162, 268, false),
        (0, 0, 0, false),
        (132, 100, 268, true),
        (8, 80, 289, false),
        (92, 140, 289, true),
    ];
    /// "Slot A or B?": the box's left, top and width, over the rings.
    pub(crate) const ASK_AT: (i32, i32, i32) = (8, 100, 224);
}
