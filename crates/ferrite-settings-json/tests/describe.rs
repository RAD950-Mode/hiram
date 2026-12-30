//! LINK-85: settings.json describes this build's settings record so an app can read and change it without Ferrite's
//! code. Run for each radio: `cargo nextest run -p ferrite-settings-json` and again with `--features radio-rm08`
//! (`just settings-json` writes both radios' parts and the file).

use ferrite_app::link::settings_written;
use ferrite_app::settings::Settings;
use ferrite_settings_json::{describe, file_json, is_same, radio_json, record_of, settings_of, Kind, Radio, Scratch};
use std::sync::OnceLock;

fn radio() -> &'static Radio {
    static R: OnceLock<Radio> = OnceLock::new();
    R.get_or_init(describe)
}

fn parse_path(id: &str) -> Option<Vec<u8>> {
    let mut w = id.split(' ');
    (w.next()? == "0").then_some(())?;
    w.map(|x| x.parse().ok()).collect()
}

/// LINK-85: the file is written, and is JSON (checked by a small parser: the workspace has no serde).
#[test]
fn link_85_file_generates() {
    let r = radio();
    let n: usize = r.groups.iter().map(|g| g.items.len()).sum();
    assert!(n > 80, "{} items", n);
    assert_eq!(r.record_len, record_of(&Settings::DEFAULT).len());
    assert_eq!(r.default, record_of(&Settings::DEFAULT));
    let f = file_json(&[radio_json(r)]);
    let mut p = Json { b: f.as_bytes(), i: 0 };
    p.value();
    p.ws();
    assert_eq!(p.i, f.len(), "trailing text after the JSON");
    assert!(f.contains(&format!("\"{}\": {{", r.key)));
    assert!(f.contains("\"format\": \"ferrite-settings-1\""));
}

/// LINK-85: every item's choices differ under its masks, and the default record holds its default.
#[test]
fn link_85_choices_distinct() {
    let r = radio();
    for it in r.groups.iter().flat_map(|g| &g.items) {
        if it.kind != Kind::Readonly {
            assert!(it.choices.len() >= 2, "{} {}: {} choices", it.id, it.name, it.choices.len());
            assert!(it.default.is_some(), "{} {}: no default", it.id, it.name);
        }
        for (i, c) in it.choices.iter().enumerate() {
            assert_eq!(c.value.len(), it.bytes.len(), "{} {}", it.id, it.name);
            assert!(c.value.iter().zip(&it.bytes).all(|(v, (_, m))| v & !m == 0), "{} {}: bits outside the mask", it.id, it.name);
            assert!(!it.choices[..i].iter().any(|d| d.value == c.value), "{} {}: {} twice", it.id, it.name, c.label);
        }
        if !it.choices.is_empty() {
            assert_eq!(it.default, it.choice_in(&r.default), "{} {}", it.id, it.name);
        }
    }
}

/// LINK-85: each choice written into the default record reads back through ferrite's own load as that choice (as
/// `get` shows it), and, for a changeable item, survives the link's write rule (LINK-5) too.
#[test]
fn link_85_choices_read_back() {
    let r = radio();
    let mut sc = Scratch::new();
    let ds = settings_of(&r.default);
    for it in r.groups.iter().flat_map(|g| &g.items) {
        let Some(p) = parse_path(&it.id) else { continue };
        for (i, c) in it.choices.iter().enumerate() {
            let mut rec = r.default.clone();
            it.write(&mut rec, i);
            sc.load(&settings_of(&rec));
            assert_eq!(sc.get(&p, &it.name).as_deref(), Some(c.label.as_str()), "{} {}", it.id, it.name);
            assert_eq!(it.choice_in(&rec), Some(i));
            if it.kind != Kind::Readonly && !c.radio_only {
                sc.load(&settings_written(&ds, &rec));
                assert_eq!(sc.get(&p, &it.name).as_deref(), Some(c.label.as_str()), "{} {} over the link", it.id, it.name);
            }
        }
    }
}

/// LINK-85: no two changeable items share a bit (but two rows of one setting, the same bits and choices).
#[test]
fn link_85_masks_apart() {
    let r = radio();
    let items: Vec<_> = r.groups.iter().flat_map(|g| &g.items).filter(|i| i.kind != Kind::Readonly).collect();
    for (n, a) in items.iter().enumerate() {
        for b in &items[n + 1..] {
            let overlap = a.bytes.iter().any(|&(o, m)| b.bytes.iter().any(|&(p, k)| o == p && m & k != 0));
            assert!(!overlap || is_same(a, b), "{} {} and {} {} share bits", a.id, a.name, b.id, b.name);
        }
    }
}

/// Just enough JSON to say whether text is JSON.
struct Json<'a> {
    b: &'a [u8],
    i: usize,
}

impl Json<'_> {
    fn ws(&mut self) {
        while self.b.get(self.i).is_some_and(|c| c.is_ascii_whitespace()) {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: u8) {
        self.ws();
        assert_eq!(self.b.get(self.i), Some(&c), "expected {:?} at {}", c as char, self.i);
        self.i += 1;
    }

    fn peek(&mut self) -> u8 {
        self.ws();
        self.b[self.i]
    }

    fn string(&mut self) {
        self.eat(b'"');
        loop {
            match self.b[self.i] {
                b'"' => break,
                b'\\' => self.i += 2,
                c => {
                    assert!(c >= 0x20, "a control byte in a string at {}", self.i);
                    self.i += 1;
                }
            }
        }
        self.i += 1;
    }

    fn value(&mut self) {
        match self.peek() {
            b'{' => {
                self.eat(b'{');
                if self.peek() != b'}' {
                    loop {
                        self.string();
                        self.eat(b':');
                        self.value();
                        if self.peek() == b',' {
                            self.eat(b',');
                        } else {
                            break;
                        }
                    }
                }
                self.eat(b'}');
            }
            b'[' => {
                self.eat(b'[');
                if self.peek() != b']' {
                    loop {
                        self.value();
                        if self.peek() == b',' {
                            self.eat(b',');
                        } else {
                            break;
                        }
                    }
                }
                self.eat(b']');
            }
            b'"' => self.string(),
            b'n' | b't' | b'f' => {
                let w: &[u8] = [&b"null"[..], b"true", b"false"].into_iter().find(|w| self.b[self.i..].starts_with(w)).expect("a literal");
                self.i += w.len();
            }
            c if c.is_ascii_digit() || c == b'-' => {
                self.i += 1;
                while self.b[self.i].is_ascii_digit() {
                    self.i += 1;
                }
            }
            c => panic!("unexpected {:?} at {}", c as char, self.i),
        }
    }
}
