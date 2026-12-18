//! The RM-08's drive view's menu row (0 7 3 5, the `drive-view` feature; the view itself is [`crate::drive`]).
//!
//! Its help line is here, in a `z_` file, so it is among the text pack's last texts (build.rs reads `src/` in name
//! order), and a radio without the feature leaves the `z_` files' texts out of its pack: the RT-950 Pro's pack is the
//! same as without the RM-08.

/// MENU 0 7 3 5: a whole item for `items!`'s tail (after 0 7 3 4, so the numbers above keep theirs).
macro_rules! row {
    () => {
        concat!("Drive view|Auto|", txtc!("Big home for driving: Auto shows it while moving."), "\0")
    };
}
pub(crate) use row;
