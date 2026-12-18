#!/usr/bin/env python3
"""DEC-7.2: host tests for tools/stallcheck.py: `python3 -m unittest discover -s tools/tests`.

0.9.12 and 0.9.13 cut POCSAG pages sent back to back (a Discord report, Dec 11, 2026): a page's message sound was
awaited whole in the Radio task (beep.rs, dac_notes: `Timer::after_millis(ms)`, 276 ms), past the BK4829's 8-word
FIFO. These feed the check made-up Radio task sources: a sound awaited whole fails it; the same through
`sound_wait`, and short literal waits, pass; and the tree as it is passes.
"""
import os
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..")
CHECK = os.path.join(HERE, "stallcheck.py")


def run(files):
    """stallcheck over a made-up tree with `files` ({name: source}) in firmware/src/tasks/radio: (exit, output)."""
    with tempfile.TemporaryDirectory() as root:
        d = os.path.join(root, "firmware/src/tasks/radio")
        os.makedirs(d)
        for name, src in files.items():
            with open(os.path.join(d, name), "w") as f:
                f.write(src)
        r = subprocess.run([sys.executable, CHECK, root], capture_output=True, text=True)
        return r.returncode, r.stdout


# the allowed functions must exist (a stale entry fails), so every made-up tree carries them
ALLOWED_STUBS = {
    "mod.rs": "async fn task() { Timer::at(wake).await; }\n",
    "hw.rs": "async fn wait_ms(&mut self, ms: u32) { Timer::after_millis(ms as u64).await }\n",
    "shadow.rs": "fn delay_us(&mut self, us: u32) { self.bus.delay_us(us) }\n",
    "tune.rs": "async fn tune_chip() { Timer::after_millis(ms as u64).await; }\n",
    "tx.rs": "async fn tail_elim() { Timer::after_millis(T as u64).await; }\nasync fn play_keyed() { Timer::after_millis(ms as u64).await; }\n"
    "async fn tx_warn() { Timer::after_millis(W as u64).await; }\n",
}
BEEP_OK = """
pub(super) async fn sound_wait(&mut self, us: u64) {
    Timer::after((end - now).min(slice)).await;
}
async fn hold(ms: u16) { Timer::after_millis(d as u64).await; }
async fn boot_sound(&mut self) { Timer::at(t0).await; }
pub(super) async fn dac_notes(&mut self, notes: &[Step]) {
    self.sound_wait(30_000).await;
    for &(hz, ms) in notes { self.sound_wait(ms as u64 * 1000).await; }
}
"""
BEEP_0913 = BEEP_OK.replace("    for &(hz, ms) in notes { self.sound_wait(ms as u64 * 1000).await; }",
                            "    for &(hz, ms) in notes { Timer::after_millis(ms as u64).await; }")


class StallCheck(unittest.TestCase):
    def test_the_broadcast_crystal_wait_awaited_whole_fails(self):
        # ferrite#583: the SI4732's 500 ms crystal wait, awaited whole when the broadcast came on, stopped the pager's
        # FIFO reads; it goes through sound_wait now, and the old form is no longer allowed
        old = ALLOWED_STUBS["mod.rs"] + "async fn broadcast(&mut self) { Timer::after_millis(500).await; }\n"
        code, out = run({**ALLOWED_STUBS, "beep.rs": BEEP_OK, "mod.rs": old})
        self.assertEqual(code, 1, out)
        self.assertIn("broadcast", out)
        new = ALLOWED_STUBS["mod.rs"] + "async fn broadcast(&mut self) { self.sound_wait(500_000).await; }\n"
        code, out = run({**ALLOWED_STUBS, "beep.rs": BEEP_OK, "mod.rs": new})
        self.assertEqual(code, 0, out)

    def test_a_sound_awaited_whole_fails(self):
        code, out = run({**ALLOWED_STUBS, "beep.rs": BEEP_0913})
        self.assertEqual(code, 1, out)
        self.assertIn("dac_notes", out)

    def test_through_sound_wait_passes(self):
        code, out = run({**ALLOWED_STUBS, "beep.rs": BEEP_OK})
        self.assertEqual(code, 0, out)

    def test_a_long_literal_wait_fails_and_a_short_one_passes(self):
        long = {**ALLOWED_STUBS, "beep.rs": BEEP_OK, "same.rs": "async fn same_tick() { Timer::after_millis(120).await; }\n"}
        self.assertEqual(run(long)[0], 1)
        short = {**long, "same.rs": "async fn same_tick() { Timer::after_millis(10).await; }\n"}
        self.assertEqual(run(short)[0], 0)

    def test_a_stale_allowed_entry_fails(self):
        stubs = {**ALLOWED_STUBS, "beep.rs": BEEP_OK, "tx.rs": "async fn play_keyed() { Timer::after_millis(ms as u64).await; }\n"}
        code, out = run(stubs)
        self.assertEqual(code, 1)
        self.assertIn("tail_elim", out)

    def test_the_tree_passes(self):
        r = subprocess.run([sys.executable, CHECK], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout)


if __name__ == "__main__":
    unittest.main()
