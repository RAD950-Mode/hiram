//! The edit screen's drawing on the RT-950 Pro (`ui-rt950`, the default UI): upstream's, moved here whole.

use crate::screens::edit::*;
use crate::screens::Cx;
use crate::chan::ChannelStore;
use crate::slot::GRID;
use crate::App;
use ferrite_ui::panel::Panel;
use ferrite_ui::text::Buf;
use ferrite_ui::widgets as w;

/// [`Edit`]'s drawing.
pub(super) fn render(this: Edit, app: &mut App, lcd: &mut impl Panel, cx: &Cx<impl ChannelStore>) {
    let (live, cell) = (cx.live, this.cell);
    let a = app.active;
    let mut head = Buf::<32>::new();
    app.head_text(a, live, cx.store, &mut head);
    if app.dirty(R_TOP, Mix::new().h(&a).h(&head).get()) {
        w::badge(lcd, 7, 26, a, true, BG);
        w::field(lcd, 21, 6, 25, 42, 38, b"", const { &w::st(&UI_12, SUB, BG, Align::Left) });
        w::field(lcd, 27, 164, 25, 42, 38, w::fit_name(head.as_bytes(), &UI_12, 164), const { &w::st(&UI_12, SUB, BG, Align::Left) }); // HOME-4.3
        w::tag(lcd, 232, 25, b"EDIT", BLUE, BG); // EDIT-1
    }
    let f = app.label(a, app.shown_freq(a, live)); // VFO-18.2: the 8.33 kHz channel name
    // R_FREQ is grid cell 6's region (R_ROW + 6): the frequency uses R_SUB.
    if app.dirty(R_SUB, Mix::new().h(&f).get()) {
        w::freq(lcd, 7, 232, 76, f, &DIG_46, &DIG_28, TEXT, SUB, BG);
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
        let (x, y) = (7 + (i as i32 % 3) * 77, 85 + (i as i32 / 3) * 36);
        app.grid_cell(lcd, i, x, y, 72, 31, item.label().as_bytes(), v.as_bytes(), focused, grey);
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
                w::field(lcd, 7, 226, 190, 207, 202, b.as_bytes(), const { &w::st(&UI_12, AMBER, BG, Align::Left) });
            }
            None if vfo => w::key_line(lcd, 7, 233, 202, "Hold 9", "save as a channel", BG),
            None => w::key_line(lcd, 7, 233, 202, "Hold 0", "jumps to the home channel", BG),
        }
    }
    other_slots(app, lcd, live);
}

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
