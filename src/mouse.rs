//! Clicks in the menus of the games, that know nothing about a mouse. It works with any game because it only looks at the
//! picture: it presses a direction, sees what moved (the cursor), brings it to the click, then presses A.

const A: u16 = 1;
const B: u16 = 2;
const RIGHT: u16 = 1 << 4;
const LEFT: u16 = 1 << 5;
const UP: u16 = 1 << 6;
const DOWN: u16 = 1 << 7;
const PRESS: u32 = 3; // frames
const QUIET: u32 = 7; // frames without any change: the menu has answered
const SETTLED: u32 = 3; // the same, once something has moved
const PATIENCE: u32 = 40;
const CALM: u32 = 20; // frames after a fade before a click counts: menus often come a bit later
const WAIT: u32 = 60; // but no longer than that: some pictures never rest
/// A point that changed that often lately is animated by the game, whatever is pressed.
const BUSY: u8 = 3;

#[derive(Default)]
pub struct Mouse { last: Vec<u16>, changes: Vec<u8>, frame: u32, width: usize, calm: u32, asked: Option<[i32; 2]>, since: u32, again: bool, job: Option<Job> }

/// `cursor`: where it was last seen, `far` from the row of the click. `found`: it is on the right row. `step`: between two rows.
struct Job { click: [i32; 2], key: u16, frames: u32, quiet: u32, moved: bool, before: Vec<u16>, stage: Stage, step: i32, far: i32, cursor: Option<Spot>, found: bool, tries: u32 }
#[derive(Clone, Copy, PartialEq, Debug)]
enum Stage { Last, Down, Up, Rows, Columns, Back }
/// Left, top, right and bottom, the last two not included.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Spot([i32; 4]);
impl Spot {
    fn middle(&self, axis: usize) -> i32 { (self.0[axis] + self.0[axis + 2]) / 2 }
    fn size(&self, axis: usize) -> i32 { self.0[axis + 2] - self.0[axis] }
    /// Whether this is a whole button or card, with the click in it.
    fn holds(&self, click: [i32; 2]) -> bool { self.size(0) >= 20 && self.size(1) >= 10 && (0..2).all(|k| (self.0[k]..self.0[k + 2]).contains(&click[k])) }
}

impl Mouse {
    /// A left click, in GBA pixels from the corner of the picture. The last one wins.
    pub fn ask(&mut self, x: i32, y: i32) { (self.asked, self.since, self.again, self.job) = (Some([x, y]), self.frame, true, None) }
    /// The click to answer now: during a fade, the menu is not there yet.
    pub fn due(&mut self) -> Option<[i32; 2]> { if self.calm >= CALM || self.frame > self.since + WAIT { self.asked.take() } else { None } }

    /// A single key: right button, wheel, or a click where there is no menu.
    pub fn tap(&mut self, key: u16) { self.job = Some(self.start([0; 2], key, Stage::Last)) }
    pub fn back(&mut self) { self.tap(B) }
    pub fn act(&mut self) { self.tap(A) }
    pub fn wheel(&mut self, up: bool) { self.tap(if up { UP } else { DOWN }) }
    /// A click that is for a menu.
    pub fn click(&mut self, x: i32, y: i32) { self.job = Some(self.start([x, y], DOWN, Stage::Down)) }
    pub fn stop(&mut self) { (self.asked, self.job) = (None, None) }
    fn start(&self, click: [i32; 2], key: u16, stage: Stage) -> Job {
        Job { click, key, frames: 0, quiet: 0, moved: false, before: self.last.clone(), stage, step: 16, far: 999, cursor: None, found: false, tries: 0 }
    }

    /// The keys to hold, to be called after each frame of the game.
    pub fn keys(&mut self, fb: &[u16], width: usize) -> u16 {
        self.frame += 1;
        if width != self.width || fb.len() != self.last.len() { *self = Mouse { last: fb.to_vec(), changes: vec![0; fb.len()], width, ..Mouse::default() } }
        let (mut moved, mut all) = (false, 0);
        // While the cursor is led around, its own moves are no animation
        let one = self.job.is_none() as u8;
        for ((old, new), n) in self.last.iter_mut().zip(fb).zip(&mut self.changes) {
            if old != new { moved |= *n < BUSY; all += 1; *old = *new; *n = n.saturating_add(one) }
        }
        // A fade or another page: that is no animation, and what was known is gone. A black screen is part of it
        if all * 16 > fb.len() {
            // A window that opens is ready sooner
            self.calm = if all * 3 > fb.len() { 0 } else { self.calm.min(CALM - 6) };
            self.changes.fill(0);
            // Too late to be an answer: the menu was still on its way. Once more, from the start
            if let Some(job) = self.job.take_if(|j| j.stage == Stage::Down && j.frames > PRESS + 2 && self.again) { (self.asked, self.since, self.again) = (Some(job.click), self.frame, false) }
        } else if fb.iter().any(|c| *c != fb[0]) { self.calm += 1 }
        if self.frame % 32 == 0 && self.job.is_none() { for n in &mut self.changes { *n /= 2 } }
        let Some(job) = &mut self.job else { return 0 };
        job.frames += 1;
        job.moved |= moved;
        if job.frames <= PRESS { return job.key }
        job.quiet = if moved { 0 } else { job.quiet + 1 };
        if job.quiet < if job.moved { SETTLED } else { QUIET } && job.frames < PATIENCE { return 0 }
        let mut job = self.job.take().unwrap();
        if let Some((key, stage)) = self.next(&mut job) {
            (job.key, job.stage, job.frames, job.quiet, job.moved, job.tries) = (key, stage, 0, 0, false, job.tries + 1);
            job.before.copy_from_slice(&self.last);
            if job.tries < 40 { self.job = Some(job) }
        }
        0
    }

    /// What to press now that the menu has answered. None: it is over.
    fn next(&self, job: &mut Job) -> Option<(u16, Stage)> {
        let axis = (job.key & (UP | DOWN) != 0) as usize;
        let hop = if job.stage == Stage::Last { None } else { self.hop(&job.before, axis, job.key & (RIGHT | DOWN) != 0, job.click) };
        let accept = Some((A, Stage::Last));
        let back = |key: u16| match key { DOWN => UP, UP => DOWN, RIGHT => LEFT, _ => RIGHT };
        match (job.stage, hop) {
            (Stage::Last, _) => None,
            (Stage::Down, None) => Some((UP, Stage::Up)),
            // Nothing to choose: a dialogue
            (Stage::Up, None) => accept,
            (Stage::Back, _) => accept,
            // The last row
            (Stage::Rows, None) => if job.far.abs() <= job.step / 2 + 2 { self.column(job, job.cursor?) } else { None },
            (Stage::Down | Stage::Up | Stage::Rows | Stage::Columns, Some((_, to))) if to.holds(job.click) => accept,
            (Stage::Columns, None) => accept,
            (Stage::Columns, Some((_, to))) => if job.key == RIGHT && to.0[0] > job.click[0] + 4 { Some((LEFT, Stage::Back)) } else { self.column(job, to) },
            (stage, Some((from, to))) => {
                let (far, by) = (job.click[1] - to.middle(1), to.middle(1) - from.middle(1));
                if job.found { return self.column(job, to) }
                if stage == Stage::Rows && far.abs() >= job.far.abs() {
                    // The one before was the nearest, if the click was on it at all
                    job.found = true;
                    return (job.far.abs() <= job.step / 2 + 2).then_some((back(job.key), Stage::Rows));
                }
                // From one end to the other, that is not the distance between two rows
                if (by > 0) == (job.key == DOWN) { job.step = by.abs().clamp(8, 48) }
                (job.far, job.cursor) = (far, Some(to));
                if far.abs() > 6 { Some((if far > 0 { DOWN } else { UP }, Stage::Rows)) } else { self.column(job, to) }
            }
        }
    }

    /// The cursor is on the right row: goes to the right column if there are several, or chooses.
    fn column(&self, job: &Job, at: Spot) -> Option<(u16, Stage)> {
        let x = job.click[0];
        let arrow = at.size(0) < 20; // otherwise it goes around what it shows
        if x < at.0[0] - 8 { Some((LEFT, Stage::Columns)) }
        else if arrow && x > at.0[2] + 16 && self.blank(&at, x) || !arrow && x > at.0[2] { Some((RIGHT, Stage::Columns)) }
        else { Some((A, Stage::Last)) }
    }

    /// Whether a wide blank lies between the cursor and `x`: there may be another column of choices.
    fn blank(&self, cursor: &Spot, x: i32) -> bool {
        let y = cursor.middle(1);
        let column = |x: i32| (y - 4..y + 4).map(|y| self.last[(y.max(0) as usize).min(159) * self.width + x as usize]).collect::<Vec<_>>();
        let (mut n, mut most) = (0, 0);
        for x in cursor.0[2] + 1..x.min(self.width as i32 - 1) {
            let (a, b) = (column(x), column(x + 1));
            n = if a == b && a.iter().all(|c| *c == a[0]) { n + 1 } else { 0 };
            most = most.max(n);
        }
        most >= 12
    }

    /// The cursor, before and after: two places that look alike, one that was emptied and one that was filled.
    fn hop(&self, before: &[u16], axis: usize, forward: bool, click: [i32; 2]) -> Option<(Spot, Spot)> {
        let (w, h) = (self.width as i32, (self.last.len() / self.width) as i32);
        // Menus are on the original screen: the margins only shine like what is next to them
        let e = (self.width - 240) / 2;
        let mut left: Vec<bool> = before.iter().zip(&self.last).zip(&self.changes).enumerate()
            .map(|(i, ((a, b), n))| a != b && *n < BUSY && (e..e + 240).contains(&(i % self.width))).collect();
        // Another page, or the whole picture scrolls
        if left.iter().filter(|c| **c).count() * 3 > left.len() { return None }
        let mut spots = Vec::new();
        for i in 0..left.len() {
            if !left[i] { continue }
            left[i] = false;
            let mut s = Spot([w, h, 0, 0]);
            let mut todo = vec![i as i32];
            while let Some(i) = todo.pop() {
                let (x, y) = (i % w, i / w);
                s = Spot([s.0[0].min(x), s.0[1].min(y), s.0[2].max(x + 1), s.0[3].max(y + 1)]);
                for v in (y - 2).max(0)..(y + 3).min(h) { for u in (x - 2).max(0)..(x + 3).min(w) {
                    let j = v * w + u;
                    if std::mem::take(&mut left[j as usize]) { todo.push(j) }
                } }
            }
            spots.push(s);
        }
        // Buttons of any shape light up: the cursor just came to the one of the click, or left it
        if let Some(q) = spots.iter().find(|s| s.holds(click)) {
            if let Some(p) = spots.iter().filter(|p| *p != q && p.size(0) >= 20 && p.size(1) >= 10).max_by_key(|p| p.size(0) * p.size(1)) {
                return Some(if (q.middle(axis) > p.middle(axis)) == forward { (*p, *q) } else { (*q, *p) });
            }
        }
        // Part of a place that is of one color in a picture: its background
        let empty = |fb: &[u16], s: &Spot| {
            let all: Vec<u16> = (s.0[1]..s.0[3]).flat_map(|y| (s.0[0]..s.0[2]).map(move |x| (y * w + x) as usize)).map(|i| fb[i]).collect();
            let mut sorted = all.clone();
            sorted.sort_unstable();
            sorted.chunk_by(|a, b| a == b).map(|c| c.len()).max().unwrap_or(0) as f32 / all.len() as f32
        };
        let mut best: Option<(f32, Spot, Spot)> = None;
        for p in &spots { for q in &spots {
            let same = (0..2).all(|k| (p.size(k) - q.size(k)).abs() <= 2) && (p.middle(1 - axis) - q.middle(1 - axis)).abs() <= 2;
            if p == q || !same || p.size(0) < 4 || p.size(1) < 4 { continue }
            let clear = |s: &Spot| empty(&self.last, s) - empty(before, s);
            // What left the first place is now in the second one, whole
            let (w1, h1) = (p.size(0).min(q.size(0)), p.size(1).min(q.size(1)));
            let point = |s: &Spot, i: i32| ((s.0[1] + i / w1) * w + s.0[0] + i % w1) as usize;
            let copied = (0..w1 * h1).filter(|i| before[point(p, *i)] == self.last[point(q, *i)]).count() as f32 / (w1 * h1) as f32;
            // Letters that changed also look like that by chance: the biggest pair wins
            let score = (copied - 0.5).max(0.0) + clear(p) - clear(q) + (p.size(0) * p.size(1)).min(400) as f32 / 400.0 + if (q.middle(axis) > p.middle(axis)) == forward { 0.3 } else { 0.0 };
            if best.is_none_or(|b| score > b.0) { best = Some((score, *p, *q)) }
        } }
        if let Some((_, p, q)) = best.filter(|b| b.0 > 0.5) { return Some((p, q)) }
        // Bars that touch each other make a single place: the cursor is in the half where it went
        let bar = spots.iter().filter(|s| s.size(1 - axis) >= 40 && (16..=80).contains(&s.size(axis))).max_by_key(|s| s.size(0) * s.size(1))?;
        let (mut a, mut b) = (*bar, *bar);
        (a.0[axis + 2], b.0[axis]) = (bar.middle(axis), bar.middle(axis));
        Some(if forward { (a, b) } else { (b, a) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROWS: [i32; 4] = [24, 40, 68, 82]; // a title in between
    /// A menu with an arrow, `columns` x 4 choices, 60 pixels wide. Returns what was chosen.
    fn choose(columns: i32, start: [i32; 2], x: i32, y: i32) -> Option<[i32; 2]> {
        let (mut m, mut at, mut held) = (Mouse::default(), start, 0);
        for f in 0..900 {
            let mut fb = vec![0x7FFF; 240 * 160];
            for r in 0..4usize { for c in 0..columns { for i in 0..5 * 8 { if i % 3 > 0 { fb[((ROWS[r] + i % 8) * 240 + 110 + c * 60 + i / 8 * 4) as usize] = 0 } } } }
            for i in 0..8 { for k in 0..=(i as i32).min(7 - i as i32) { fb[((ROWS[at[1] as usize] + i as i32) * 240 + 101 + at[0] * 60 + k) as usize] = 0 } }
            // Something else is animated, and a text follows the choice
            for i in 0..36 { fb[(8 + f / 8 % 4 + i / 6) as usize * 240 + 20 + i as usize % 6] = 31 }
            for i in 0..300 { if (i * 7 + at[1] * 13 + at[0] * 5) % 4 == 0 { fb[((140 + i % 8) * 240 + 10 + i / 8 * 3) as usize] = 0 } }
            // The menu comes back from a fade; an earlier click is forgotten
            if (60..76).contains(&f) { fb.iter_mut().for_each(|c| *c &= 0x0421 * (f as u16 - 60)) }
            if f == 70 { m.ask(120, 26) }
            if f == 72 { m.ask(x, y) }
            let keys = m.keys(&fb, 240);
            if let Some([x, y]) = m.due() { m.click(x, y) }
            let new = keys & !held;
            held = keys;
            if new & A != 0 { return Some(at) }
            if new & DOWN != 0 { at[1] = (at[1] + 1) % 4 }
            if new & UP != 0 { at[1] = (at[1] + 3) % 4 }
            if new & RIGHT != 0 { at[0] = (at[0] + 1).min(columns - 1) }
            if new & LEFT != 0 { at[0] = (at[0] - 1).max(0) }
        }
        None
    }

    #[test]
    fn a_click_chooses_what_it_points_at() {
        for start in 0..4 { for row in 0..4 { assert_eq!(choose(1, [0, start], 120, ROWS[row as usize] + 4), Some([0, row]), "from {start}") } }
        for start in [[0, 0], [1, 1], [1, 3]] { for column in 0..2 { for row in 0..4 {
            assert_eq!(choose(2, start, 120 + column * 60, ROWS[row as usize] + 4), Some([column, row]), "from {start:?}");
        } } }
        // On the edge of a row
        assert_eq!(choose(1, [0, 0], 120, 78), Some([0, 2]));
        // Under the menu, there is nothing to choose
        assert_eq!(choose(1, [0, 0], 120, 130), None);
    }
}
