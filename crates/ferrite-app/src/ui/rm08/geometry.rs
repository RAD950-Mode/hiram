//! The RM-08's UI (`ui-rm08`), and Ferrite XL's until it has its own's numbers for the screens whose drawing differs from the other UIs' only in them (ui/UI-LAYERS.md):
//! one module per screen, each the same names in every UI's file. Shared code reads them as
//! `crate::screens::geometry::<screen>::NAME`.


/// screens/permit.rs
pub(crate) mod permit {
    #[allow(unused_imports)]
    use crate::screens::permit::*;
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// The first row's top and each row's height. (The RM-08's short screen: the lines closer, 21 px rows, and the
    /// total on the last line above the hints; "Never sent on air." has no room there.)
    pub(crate) const ROW_Y: i32 = 68;
    pub(crate) const ROW_H: i32 = 21;
    /// The text lines: the state (y, bottom, baseline), the column heads, the total, the note under it.
    pub(crate) const STATE_Y: (i32, i32, i32) = (25, 45, 41);
    pub(crate) const HEAD_Y: (i32, i32, i32) = (46, 66, 62);
    pub(crate) const TOTAL_Y: (i32, i32, i32) = (w::HINT_Y - 21, w::HINT_Y - 1, w::HINT_Y - 5);
    /// The state's and the total's lines.
    pub(crate) const STATE_LINES: i32 = 1;
    pub(crate) const TOTAL_LINES: i32 = 1;
    pub(crate) const NOTE: bool = false;
    /// A row's text baseline below its top.
    pub(crate) const ROW_BASE: i32 = 17;
    /// A row's field height (the RM-08's 16 px text needs all but a row of its 21).
    pub(crate) const ROW_FH: i32 = ROW_H - 1;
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

    /// The editor head's rows (top, bottom, baseline) and the head's left edge; the head's width bounds (the RM-08's
    /// 16 px: "VFO · Airband" is 130 px).
    pub(crate) const EH: (i32, i32, i32, i32) = (w::SBAR_H + 1, 40, 38, 30);
    pub(crate) const HC: (i32, i32) = (90, 130);

    /// How much further left the entry head's badge sits (the 16 px head is wider).
    pub(crate) const BADGE_DX: i32 = 4;

    /// The entry head's badge's top.
    pub(crate) const BADGE_Y: i32 = w::SBAR_H;

    /// Room after the entry head's text before its field.
    pub(crate) const HEAD_PAD: i32 = 8;

    /// A field's value line one row higher in 16 px text.
    pub(crate) const VALUE_UP: i32 = 1;

    /// The keypad's columns: 3 x 4 on the portrait screen, 4 x 3 on the landscape one.
    pub(crate) const KEY_COLS: i32 = 4;

    /// The keypad's keys in drawing order, row by row.
    pub(crate) const KEY_ORDER: [u8; 12] = [1, 2, 3, 10, 4, 5, 6, 0, 7, 8, 9, 11];
}

/// screens/qmenu.rs
pub(crate) mod qmenu {
    #[allow(unused_imports)]
    use crate::screens::qmenu::*;
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// The box's left edge (it is centred).
    pub(crate) const BOX_X: i32 = 32;
    pub(crate) const NAME_X: i32 = BOX.0 + 64;
    /// The state's width: "auto" (GPS-1) the widest.
    pub(crate) const VAL_W: i32 = 40;
}

/// screens/table.rs
pub(crate) mod table {
    #[allow(unused_imports)]
    use crate::screens::table::*;
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// Rows a scrolled table keeps below the selected one (the landscape list one more).
    pub(crate) const SCROLL_AHEAD: usize = 1;

    /// A wrapping row put on one line to keep a table above the hint bar (DISP-31, ferrite#575): drawn at the table's
    /// row height (true) or 19 px (false). Here: the table's own row height: its 16 px rows.
    pub(crate) const ONE_LINE_AT_ROW_H: bool = true;

    /// A one-line row's height in a wrapping table: 19 px (its one-line rows are drawn at the row height).
    pub(crate) const ONE_LINE_H: i32 = 19;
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
    /// Two-line rows: 32 px, eight on a page (the AprsHeard mock-up); the RM-08's 16 px lines, 42 px, four.
    pub(crate) const ROW2_H: i32 = 42; // (42: four under the RM-08's taller bars)
    /// Compact two-line rows ([`Row2::compact`]): 25 px, the title in the 12 px bold font; ten on a page (APRS-59).
    /// The RM-08's text is never under 16 px: its compact rows are its normal ones.
    pub(crate) const ROW2C_H: i32 = ROW2_H;
    /// One-line rows: 23 px; nine on a page above a help box, eleven without one.
    pub(crate) const ROW1_H: i32 = 26;
    /// The tag column: wide enough for "iGate", "Pager" and "Selcall".
    pub(crate) const TAG_W: i32 = 62;

    /// A two-line row's metrics, normal and compact ([`crate::screens::lists::Row2`]).
    pub(crate) static GEO: [Geo; 2] = // the RM-08's 16 px lines: the tag's box 20 rows round the first line's capitals, the second line 20 px under it
        [
            Geo { h: ROW2_H, tag: (3, 20, 18, 4, 22), arrow: 12, base: 18, rows: (1, 23), sub: (37, 23) },
            Geo { h: ROW2C_H, tag: (3, 20, 18, 4, 22), arrow: 12, base: 18, rows: (1, 23), sub: (37, 23) },
        ];
}

/// screens/zones.rs
pub(crate) mod zones {
    pub(crate) const PV_R: i32 = W - 8;
    #[allow(unused_imports)]
    use crate::screens::zones::*;
    use crate::screens::lists::LIST_Y;
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// A chip in a list row: down from the row's top, and its height.
    pub(crate) const CHIP_BOX: (i32, i32) = (2, 17);

    pub(crate) const ZROWS: u16 = 7;
    /// A landscape screen (the RM-08's): the list in a column at the left, seven 24 px rows; the preview beside it.
    /// The list's row height and width.
    pub(crate) const ZH: i32 = 24;
    /// (The RM-08's 16 px: 206, "Repeaters" whole beside its chips; the preview narrower.)
    pub(crate) const ZW: i32 = 206;
    /// The preview's column: x from PV_X, its text from PV_X + 8 to PV_R.
    pub(crate) const PV_X: i32 = ZW + 4;
    /// The preview panel: from under the list (y 188) to the hint bar.
    pub(crate) const PV_Y: i32 = LIST_Y;
    /// (Three on the RM-08: its 16 px rows are taller.)
    pub(crate) const PV_ROWS: usize = 3;
    /// A previewed channel's row: one line, or two on a landscape screen (the name, then the place and frequency).
    pub(crate) const PV_ROW_H: i32 = 36;
    /// The zone editor's rows on a landscape screen: 22 px, 21 under the RM-08's taller list header (its eight rows
    /// above the hint bar).
    pub(crate) const ZE_H: i32 = 21;
}

/// screens/status.rs
pub(crate) mod status {
    #[allow(unused_imports)]
    use crate::screens::status::*;
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// The status page's row height (the 16 px rows a little closer, so all of them fit).
    pub(crate) const ROW_H: i16 = 17;

    /// The rows' style: the value against the right, on the label's line.
    pub(crate) const STYLE: w::KvStyle = w::KV_STATUS;

    /// The supply's warning levels without their words (the 16 px row: "11.7 / 10.6 V").
    pub(crate) const SHORT_LEVELS: bool = true;
}

/// screens/dtmf.rs
pub(crate) mod dtmf {
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// The dialer's typed digits' box top, the line naming the slot it sends on (top, and its lines), the help box's
    /// height above the hint bar.
    pub(crate) const BOX_Y: i32 = 60;
    pub(crate) const SLOT_Y: i32 = 128;
    pub(crate) const SLOT_LINES: i32 = 1;
    pub(crate) const HELP_H: i32 = 48;
    /// The memories' help box (top, height): one line above the hint bar.
    pub(crate) const MEM_HELP: (i32, i32) = (w::HINT_Y - 38, 34);
}

/// screens/coming.rs
#[cfg(not(target_os = "none"))]
pub(crate) mod coming {
    /// The note under a placeholder's chapter ("Digits follow the menu path"): its lines.
    pub(crate) const NOTE_LINES: i32 = 1;
}

/// screens/qgrid.rs
pub(crate) mod qgrid {
    #[allow(unused_imports)]
    use ferrite_ui::{fonts::*, panel::{H, W}, widgets as w};

    /// A quick page's grid: its columns (the keys move across them), a row's pitch; the heading's top; the help
    /// box's top and height.
    pub(crate) const COLS: u8 = 3;
    pub(crate) const ROW_H: i32 = 46;
    pub(crate) const HEAD_Y0: i32 = w::SBAR_H;
    pub(crate) const HELP_Y: i32 = 202;
    pub(crate) const HELP_H: i32 = 44;
}

/// screens/posentry.rs
pub(crate) mod posentry {
    #[allow(unused_imports)]
    use ferrite_ui::widgets as w;
    /// The help box (top, height): one line above the hint bar, under the page's five rows (two lines covered the
    /// fifth, "From GPS").
    pub(crate) const HELP: (i32, i32) = (w::HINT_Y - 27, 25);
}

/// screens/link.rs
pub(crate) mod link {
    /// The status page's help box (top, height): under the four rows.
    pub(crate) const HELP: (i32, i32) = (160, 48);
}

/// screens/autoreply.rs
pub(crate) mod autoreply {
    /// The heading line.
    pub(crate) const HEAD: &[u8] = b"Answers messages to you";
    /// The help box (top, height): above the hint bar.
    pub(crate) const HELP: (i32, i32) = (ferrite_ui::widgets::HINT_Y - 52, 48);
}

/// screens/fox.rs
pub(crate) mod fox {
    // 320 x 240, 16 px text: the short screen (the hint bar from row 216).
    /// The header row (the slot, its frequency, the peak): top, bottom, baseline; a rule under it.
    pub(crate) const HEAD: (i32, i32, i32) = (24, 46, 41);
    /// The level's band (home's frequency digits): top, height.
    pub(crate) const NUM: (i32, i32) = (48, 54);
    /// The bar's row: top, bottom (the bar in its middle).
    pub(crate) const BAR: (i32, i32) = (102, 124);
    /// The history graph: its top and its base line.
    pub(crate) const GRAPH: (i32, i32) = (130, 188);
    /// The row under the graph (its scale, its length): top, bottom, baseline.
    pub(crate) const FOOT: (i32, i32, i32) = (192, 214, 209);
}

/// screens/map.rs
pub(crate) mod map {
    // 320 x 240, 16 px text: the rings at the left, the counts and the one picked in a column at the right (the hint
    // bar from row 216).
    /// The rings' middle and the outer one's radius; the map's top row and right edge (the picked one's name stays in; a
    /// pick on the outer ring, 7 px each way, stays clear of the texts and rules).
    pub(crate) const CX: i32 = 93;
    pub(crate) const CY: i32 = 121;
    pub(crate) const R: i32 = 86;
    pub(crate) const MAP_TOP: i32 = 24;
    pub(crate) const MAP_RIGHT: i32 = 186;
    /// Rules: beside the map, over the lines about the one picked.
    pub(crate) const UPPER_RULE: (i32, i32, i32, i32) = (187, 26, 1, 188);
    pub(crate) const LOWER_RULE: (i32, i32, i32, i32) = (192, 109, 120, 1);
    pub(crate) use ferrite_ui::fonts::BODY_B as NAME_FONT;
    /// The texts, in `screens::map`'s order (counts, channels, farther, next, name, its second line, distance,
    /// direction, age or frequency): x, width (0: not drawn), baseline, right-aligned.
    pub(crate) const TEXT_AT: [(i32, i32, i32, bool); crate::screens::map::TEXTS] = [
        (192, 122, 41, false),
        (192, 122, 61, false),
        (192, 122, 81, false),
        (192, 122, 101, false),
        (192, 122, 128, false),
        (192, 122, 148, false),
        (192, 122, 168, false),
        (192, 122, 188, false),
        (192, 122, 208, false),
    ];
    /// "Slot A or B?": the box's left, top and width, over the lines about the one picked, which stay.
    pub(crate) const ASK_AT: (i32, i32, i32) = (88, 26, 224);
}
