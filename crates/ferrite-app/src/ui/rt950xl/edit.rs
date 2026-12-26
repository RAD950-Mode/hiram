//! The slot editor's drawing in Ferrite XL (`ui-rt950xl`): the RT-950's page in the 16 px text, its 3 x 3 grid in
//! cells 76 px wide with 3 px inside (`screens::xl::cell`), the other slots' lines 22 px under it.

use crate::screens::edit::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::slot::GRID;
use crate::App;
use ferrite_ui::panel::{Panel, W};
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// [`Edit`]'s drawing.
pub(super) fn render(this: Edit, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let (live, cell) = (cx.live, this.cell);
    let a = app.active;
    let mut head = Buf::<32>::new();
    app.head_text(a, live, cx.store, &mut head);
    if app.dirty(R_TOP, Mix::new().h(&a).h(&head).get()) {
        let tw = text4_width(b"EDIT", &BODY_B) + 10;
        let hw = W - 8 - tw - 8 - 29;
        w::badge(lcd, 7, 26, a, true, BG);
        w::field(lcd, 7 + w::BADGE, 29 - 7 - w::BADGE, 24, 46, 41, b"", const { &w::st(&BODY, SUB, BG, Align::Left) });
        w::field(lcd, 29, hw, 24, 46, 41, w::fit_name(crate::screens::xl::no_lead(head.as_bytes(), &BODY, hw), &BODY, hw), const { &w::st(&BODY, SUB, BG, Align::Left) }); // HOME-4.3
        w::tag(lcd, W - 8, 25, b"EDIT", BLUE, BG); // EDIT-1
    }
    let f = app.label(a, app.shown_freq(a, live)); // VFO-18.2: the 8.33 kHz channel name
    // R_FREQ is grid cell 6's region (R_ROW + 6): the frequency uses R_SUB.
    if app.dirty(R_SUB, Mix::new().h(&f).get()) {
        w::freq(lcd, 7, W - 8, 82, f, &DIG_46, &DIG_28, TEXT, SUB, BG);
    }
    let cfg = *app.slots[a as usize].cfg();
    for (i, item) in GRID.into_iter().enumerate() {
        let mut v = Buf::<16>::new();
        item.text(&cfg, false, &mut v);
        if item == crate::slot::Item::Offset && cfg.split {
            // "TX 145.920" is 70 px in the 62 px cell: "Split" here; hold 7 shows its TX (VFO-26.6)
            v.set(b"Split");
        }
        let focused = i as u8 == cell;
        let grey = app.greyed(item).is_some();
        let (x, y) = (4 + (i as i32 % 3) * 78, GY + (i as i32 / 3) * 42);
        if app.dirty(R_ROW + i, Mix::new().h(&item.label()).h(&v.as_bytes()).h(&focused).h(&grey).get()) {
            crate::screens::xl::cell(lcd, x, y, 76, 40, item.label().as_bytes(), v.as_bytes(), focused, grey);
        }
    }
    // The note under the grid: why the focused setting is greyed (EDIT-7), or what hold 9 does.
    let why = app.greyed(GRID[cell as usize]);
    let vfo = !app.slots[a as usize].on_channel();
    if app.dirty(R_NOTE, Mix::new().h(&why).h(&vfo).get()) {
        match why {
            Some(t) => {
                let mut b = Buf::<40>::new();
                b.push(GRID[cell as usize].label().as_bytes());
                b.push(b": ");
                b.push(t.as_bytes());
                // (a long reason without the setting's name: the cell is the focused one)
                let b = if text4_width(b.as_bytes(), &BODY) > W - 14 { t.as_bytes() } else { b.as_bytes() };
                w::field(lcd, 7, W - 14, NOTE_Y, NOTE_Y + 22, NOTE_Y + 17, w::fit_name(b, &BODY, W - 14), const { &w::st(&BODY, AMBER, BG, Align::Left) });
            }
            None if vfo => w::key_line(lcd, 7, W - 7, NOTE_Y + 17, "Hold 9", "save it", BG),
            None => w::key_line(lcd, 7, W - 7, NOTE_Y + 17, "Hold 0", "home channel", BG),
        }
    }
    app.xl_other_slots(lcd, live, w::HINT_Y - 46);
}

/// The grid's top and the note's under it.
const GY: i32 = 88;
const NOTE_Y: i32 = GY + 3 * 42;

/// The keys the layout takes itself before the grid's: none here (the grid's arrows are the shared ones).
#[inline(always)]
pub(crate) fn list_key(_app: &mut App, _cell: u8, _e: KeyEvent) -> bool {
    false
}

/// The layout's own hints: none here (the shared grid's).
#[inline(always)]
pub(crate) fn hints_override(_app: &App) -> Option<Hints> {
    None
}
