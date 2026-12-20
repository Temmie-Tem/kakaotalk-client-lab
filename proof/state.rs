// Offline compatibility sample for positive synthetic IDs. No network or account data.
use std::collections::{BTreeMap, BTreeSet};
use std::{env, fs, path::Path};

#[derive(Debug, Default, Copy, Clone)]
struct Progress {
    delivered: i64,
    read: i64,
    gap: Option<(i64, i64)>,
}

fn advance(place: &mut i64, value: i64) -> bool {
    if value <= *place {
        return false;
    }
    *place = value;
    true
}

impl Progress {
    fn apply(&mut self, event: &str, x: i64, y: i64) -> bool {
        match event {
            "commit" => return advance(&mut self.delivered, x),
            "read" => return advance(&mut self.read, x),
            "gap" => {
                let (start, end) = self.gap.unwrap_or((x, y));
                self.gap = Some((start.min(x), end.max(y)));
            }
            "resolve" => {
                if let Some((start, end)) = self.gap {
                    self.gap = if x >= end {
                        None
                    } else {
                        Some((start.max(x + 1), end))
                    };
                }
            }
            "reopen" => (),
            _ => panic!("unknown fixture operation"),
        }
        false
    }
}

type Rooms = BTreeMap<i64, Progress>;

// A minimal fixture format, independent from Go's checkpoint file.
fn roundtrip(path: &Path, rooms: &mut Rooms) {
    let mut s = String::new();
    for (room, progress) in rooms.iter() {
        let (a, b) = progress.gap.unwrap_or_default();
        s.push_str(&format!(
            "{room} {} {} {a} {b}\n",
            progress.delivered, progress.read
        ));
    }
    fs::write(path, s).unwrap();
    rooms.clear();
    for row in fs::read_to_string(path).unwrap().lines() {
        let values: Vec<i64> = row.split_whitespace().map(|x| x.parse().unwrap()).collect();
        let [id, delivered, read, a, b] = values[..] else {
            panic!("bad row")
        };
        rooms.insert(
            id,
            Progress {
                delivered,
                read,
                gap: (a != 0).then_some((a, b)),
            },
        );
    }
}

#[derive(Default)]
struct Visible(BTreeSet<i64>);

impl Visible {
    fn add(&mut self, id: i64) {
        self.0.insert(id);
        if self.0.len() > 20_000 {
            self.0.pop_first();
        }
    }
    fn target(&self, marker: i64) -> Option<i64> {
        self.0.range(..=marker).next_back().copied()
    }
}

// One complete bold span, measured in UTF-16 units, for the display fixtures.
fn bold(text: &str, pos: usize, len: usize) -> String {
    let mut bounds = BTreeMap::new();
    let mut units = 0;
    for (byte, ch) in text.char_indices() {
        bounds.insert(units, byte);
        units += ch.len_utf16();
    }
    bounds.insert(units, text.len());
    let Some(end) = pos.checked_add(len) else {
        return String::new();
    };
    let (Some(&i), Some(&j)) = (bounds.get(&pos), bounds.get(&end)) else {
        return String::new();
    };
    let escape = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    format!(
        "{}<strong>{}</strong>{}",
        escape(&text[..i]),
        escape(&text[i..j]),
        escape(&text[j..])
    )
}

fn main() {
    let fixture_dir = env::args().nth(1).expect("temporary directory");
    let path = Path::new(&fixture_dir).join("test-rooms");
    let mut rooms = Rooms::new();
    let mut index = Visible::default();
    for id in [100, 300, 200, 300, 400, 50] {
        index.add(id);
    }
    let (mut n, mut m, mut b) = (0, 0, 0);
    for line in include_str!("../evidence/cases.txt").lines() {
        let row: Vec<&str> = line.split_whitespace().collect();
        let num = |i: usize| row[i].parse::<i64>().unwrap();
        assert_eq!(row[0], "VECTOR");
        if row[1] == "bold" {
            let html = bold(row[2], num(3) as usize, num(4) as usize);
            assert_eq!(format!("[{html}]"), row[5], "{line}");
            b += 1;
        } else if row[1] == "receipt" {
            let got = index.target(num(2));
            assert_eq!(
                (got.unwrap_or_default(), got.is_some()),
                (num(3), row[4] == "true"),
                "{line}"
            );
            m += 1;
        } else {
            if row[1] == "reopen" {
                roundtrip(&path, &mut rooms);
            }
            let state = rooms.entry(num(2)).or_default();
            let changed = state.apply(row[1], num(3), num(4));
            assert_eq!(
                (
                    changed,
                    state.delivered,
                    state.read,
                    state.gap.unwrap_or_default()
                ),
                (row[5] == "true", num(6), num(7), (num(8), num(9))),
                "{line}"
            );
            n += 1;
        }
    }
    assert_eq!((n, m, b), (18, 15, 7));
    println!(
        "{}: mooo {n}/18, kakaobridge receipts {m}/15, styled text {b}/7",
        env::consts::ARCH
    );
    let mut large = Visible::default();
    for id in 1..=20_001 {
        large.add(id);
    }
    assert_eq!(
        (
            large.0.len(),
            large.0.first().copied(),
            large.target(20_001)
        ),
        (20_000, Some(2), Some(20_001))
    );
    println!("separate intended behavior: count=20000 first=2 readTarget=20001");
}
