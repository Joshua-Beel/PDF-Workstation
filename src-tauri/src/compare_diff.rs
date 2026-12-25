//! The difference between two lists of word numbers, in bounded time and memory.
//!
//! Words that occur once in both parts anchor the comparison (as in patience diff), and what lies between two anchors
//! goes to Myers' linear-space search. That search is quadratic in the number of differences, so it has a limit: a
//! part that is over it, or that is left when time runs out, becomes one change. The result is then larger than it
//! needs to be, but every word outside an edit is equal in both lists, always.
//!
//! Memory: 16 bytes for each distinct word, 8 for each anchor and a fixed table of `2 * MAX_COST` numbers.

use std::ops::Range;

/// Differences the exact search looks for from each end. Parts of up to twice this many words are always exact.
const MAX_COST: usize = 2_048;

/// The caller's answer, asked at least once for every 65,536 steps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Go { On, Hurry, Stop }

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Edit { pub(crate) old: Range<usize>, pub(crate) new: Range<usize> }

#[derive(Debug)]
pub(crate) struct Diff { pub(crate) edits: Vec<Edit>, pub(crate) coarse: bool }

#[derive(Clone, Copy, Default)]
struct Slot { old_count: u32, new_count: u32, old_at: u32, new_at: u32 }

struct Work<'a> { go: &'a mut dyn FnMut() -> Go, steps: usize, state: Go }
impl Work<'_> {
    fn step(&mut self, steps: usize) -> Go {
        self.steps += steps;
        if self.steps >= 65_536 { self.steps = 0; if self.state != Go::Stop { let answer = (self.go)(); if answer != Go::On { self.state = answer; } } }
        self.state
    }
}

/// `None` when `go` said stop. Every number must be below `words`.
pub(crate) fn diff(old: &[u32], new: &[u32], words: usize, go: &mut dyn FnMut() -> Go) -> Option<Diff> {
    let state = go();
    let mut work = Work { go, steps: 0, state };
    let mut result = Diff { edits: Vec::new(), coarse: false };
    let mut slots = vec![Slot::default(); words];
    let mut tables = (Vec::new(), Vec::new());
    // Parts still to compare, the first one last, so that edits come out in order.
    let mut parts = vec![(0..old.len(), 0..new.len())];
    while let Some((mut a, mut b)) = parts.pop() {
        while !a.is_empty() && !b.is_empty() && old[a.start] == new[b.start] { a.start += 1; b.start += 1; work.step(1); }
        while !a.is_empty() && !b.is_empty() && old[a.end - 1] == new[b.end - 1] { a.end -= 1; b.end -= 1; work.step(1); }
        if work.step(1) == Go::Stop { return None; }
        if a.is_empty() && b.is_empty() { continue; }
        if a.is_empty() || b.is_empty() { push(&mut result.edits, a, b); continue; }
        if work.state == Go::Hurry { result.coarse = true; push(&mut result.edits, a, b); continue; }
        let (common, anchors) = anchors(old, new, &a, &b, &mut slots, &mut work);
        if !common { push(&mut result.edits, a, b); continue; }
        if !anchors.is_empty() {
            let mut end = (a.end, b.end);
            for (x, y) in anchors.into_iter().rev() { parts.push((x + 1..end.0, y + 1..end.1)); end = (x, y); }
            parts.push((a.start..end.0, b.start..end.1));
            continue;
        }
        match middle(&old[a.clone()], &new[b.clone()], &mut tables, &mut work) {
            Some((x, y)) if (x, y) != (0, 0) && (x, y) != (a.len(), b.len()) && x <= a.len() && y <= b.len() => {
                parts.push((a.start + x..a.end, b.start + y..b.end));
                parts.push((a.start..a.start + x, b.start..b.start + y));
            }
            _ => { if work.state == Go::Stop { return None; } result.coarse = true; push(&mut result.edits, a, b); }
        }
    }
    if work.state == Go::Stop { return None; }
    Some(result)
}

fn push(edits: &mut Vec<Edit>, old: Range<usize>, new: Range<usize>) {
    match edits.last_mut() {
        Some(last) if last.old.end == old.start && last.new.end == new.start => { last.old.end = old.end; last.new.end = new.end; }
        _ => edits.push(Edit { old, new }),
    }
}

/// Whether the parts share any word, and the longest run in order of the words that occur exactly once in each.
fn anchors(old: &[u32], new: &[u32], a: &Range<usize>, b: &Range<usize>, slots: &mut [Slot], work: &mut Work) -> (bool, Vec<(usize, usize)>) {
    for at in a.clone() { let slot = &mut slots[old[at] as usize]; slot.old_count += 1; slot.old_at = at as u32; work.step(1); }
    for at in b.clone() { let slot = &mut slots[new[at] as usize]; slot.new_count += 1; slot.new_at = at as u32; work.step(1); }
    let mut common = false;
    // The longest increasing run of new positions: `ends[n]` is the pair that ends the best run of length n + 1.
    let mut pairs = Vec::<(u32, u32, u32)>::new();
    let mut ends = Vec::<u32>::new();
    for at in a.clone() {
        let slot = slots[old[at] as usize];
        common |= slot.new_count > 0;
        if slot.old_count != 1 || slot.new_count != 1 { continue; }
        work.step(16);
        let length = ends.partition_point(|end| pairs[*end as usize].1 < slot.new_at);
        let before = length.checked_sub(1).map_or(u32::MAX, |last| ends[last]);
        pairs.push((at as u32, slot.new_at, before));
        let index = pairs.len() as u32 - 1;
        if length == ends.len() { ends.push(index); } else { ends[length] = index; }
    }
    for at in a.clone() { slots[old[at] as usize] = Slot::default(); }
    for at in b.clone() { slots[new[at] as usize] = Slot::default(); }
    let mut run = Vec::with_capacity(ends.len());
    let mut at = ends.last().copied().unwrap_or(u32::MAX);
    while at != u32::MAX { let (x, y, before) = pairs[at as usize]; run.push((x as usize, y as usize)); at = before; }
    run.reverse();
    (common, run)
}

/// A point on a shortest path through both lists (Myers 1986, section 4b), or `None` over the limit or out of time.
fn middle(a: &[u32], b: &[u32], tables: &mut (Vec<i64>, Vec<i64>), work: &mut Work) -> Option<(usize, usize)> {
    let (n, m) = (a.len() as i64, b.len() as i64);
    let (delta, most) = (n - m, ((n + m + 1) / 2).min(MAX_COST as i64));
    let (forward, backward) = tables;
    let size = 2 * most as usize + 3;
    for table in [&mut *forward, &mut *backward] { table.clear(); table.resize(size, 0); }
    let slot = |k: i64| (k + most + 1) as usize;
    let odd = delta & 1 != 0;
    for d in 0..=most {
        for k in (-d..=d).step_by(2) {
            let start = if k == -d || k != d && forward[slot(k - 1)] < forward[slot(k + 1)] { forward[slot(k + 1)] } else { forward[slot(k - 1)] + 1 };
            let mut x = start;
            while x < n && x - k < m && a[x as usize] == b[(x - k) as usize] { x += 1; }
            if work.step((x - start) as usize + 1) != Go::On { return None; }
            forward[slot(k)] = x;
            if odd && (k - delta).abs() < d && x + backward[slot(delta - k)] >= n { return point(start, start - k, n, m); }
        }
        for k in (-d..=d).step_by(2) {
            let start = if k == -d || k != d && backward[slot(k - 1)] < backward[slot(k + 1)] { backward[slot(k + 1)] } else { backward[slot(k - 1)] + 1 };
            let mut x = start;
            while x < n && x - k < m && a[(n - 1 - x) as usize] == b[(m - 1 - x + k) as usize] { x += 1; }
            if work.step((x - start) as usize + 1) != Go::On { return None; }
            backward[slot(k)] = x;
            if !odd && (k - delta).abs() <= d && x + forward[slot(delta - k)] >= n { return point(n - x, m - (x - k), n, m); }
        }
    }
    None
}

fn point(x: i64, y: i64, n: i64, m: i64) -> Option<(usize, usize)> { ((0..=n).contains(&x) && (0..=m).contains(&y)).then_some((x as usize, y as usize)) }

#[cfg(test)]
mod tests {
    use super::*;

    fn exact(old: &[u32], new: &[u32]) -> Diff {
        let words = old.iter().chain(new).max().map_or(0, |most| *most as usize + 1);
        let result = diff(old, new, words, &mut || Go::On).unwrap();
        assert_valid(old, new, &result);
        result
    }

    /// Outside the edits both lists are equal, word for word, and the edits are in order and not empty.
    fn assert_valid(old: &[u32], new: &[u32], result: &Diff) {
        let (mut x, mut y) = (0, 0);
        for Edit { old: a, new: b } in &result.edits {
            assert!(!a.is_empty() || !b.is_empty());
            assert!(a.start >= x && b.start >= y);
            assert_eq!(old[x..a.start], new[y..b.start]);
            (x, y) = (a.end, b.end);
        }
        assert_eq!(old[x..], new[y..]);
    }

    fn shortest(old: &[u32], new: &[u32]) -> usize {
        let mut row = vec![0_usize; new.len() + 1];
        for a in old { let mut corner = 0; for (at, b) in new.iter().enumerate() { let above = row[at + 1]; row[at + 1] = if a == b { corner + 1 } else { above.max(row[at]) }; corner = above; } }
        old.len() + new.len() - 2 * row[new.len()]
    }

    struct Random(u64);
    impl Random { fn next(&mut self, below: u64) -> u64 { self.0 ^= self.0 << 13; self.0 ^= self.0 >> 7; self.0 ^= self.0 << 17; self.0 % below } }

    #[test]
    fn every_difference_is_found_in_thousands_of_random_pairs() {
        let mut random = Random(0x9e37_79b9_7f4a_7c15);
        for round in 0..20_000 {
            let letters = 1 + random.next(6);
            let list = |random: &mut Random| (0..random.next(24)).map(|_| random.next(letters) as u32).collect::<Vec<_>>();
            let (old, new) = (list(&mut random), list(&mut random));
            let result = exact(&old, &new);
            assert!(!result.coarse, "round {round}");
            assert_eq!(result.edits.is_empty(), old == new);
            // Swapping the files swaps added and removed text; it never loses a change.
            assert_eq!(exact(&new, &old).edits.is_empty(), old == new);
        }
    }

    #[test]
    fn the_exact_search_finds_a_shortest_edit() {
        let mut random = Random(42);
        for _ in 0..5_000 {
            // Every word twice or more on each side, so there are no anchors and only the exact search decides.
            let mut list = || { let mut list = (0..4 + random.next(20)).map(|_| random.next(3) as u32).collect::<Vec<_>>(); list.extend([0, 0, 1, 1, 2, 2]); list };
            let (mut old, mut new) = (list(), list());
            old.insert(0, 3); old.push(3); new.insert(0, 4); new.push(4); old.extend([3, 3]); new.extend([4, 4]);
            let (n, m) = (old.len(), new.len());
            let mut tables = (Vec::new(), Vec::new());
            let mut go = || Go::On;
            let (x, y) = middle(&old, &new, &mut tables, &mut Work { go: &mut go, steps: 0, state: Go::On }).unwrap();
            assert_eq!(shortest(&old[..x], &new[..y]) + shortest(&old[x..n], &new[y..m]), shortest(&old, &new));
        }
    }

    #[test]
    fn hostile_lists_of_a_million_words_end_in_time() {
        const MILLION: u32 = 1_000_000;
        let started = std::time::Instant::now();
        let all_different = (exact(&(0..MILLION).collect::<Vec<_>>(), &(MILLION..2 * MILLION).collect::<Vec<_>>()), "all different");
        let one_word = (exact(&vec![0; MILLION as usize], &vec![0; MILLION as usize - 7]), "one repeated word");
        let equal = exact(&(0..MILLION).collect::<Vec<_>>(), &(0..MILLION).collect::<Vec<_>>());
        for (result, name) in [all_different, one_word] { assert_eq!((result.edits.len(), result.coarse), (1, false), "{name}"); }
        assert!(equal.edits.is_empty() && !equal.coarse);
        let reversed = exact(&(0..MILLION).collect::<Vec<_>>(), &(0..MILLION).rev().collect::<Vec<_>>());
        assert!(!reversed.edits.is_empty());
        let mut random = Random(7);
        let old = (0..MILLION).map(|_| random.next(2) as u32).collect::<Vec<_>>();
        let new = (0..MILLION).map(|_| random.next(2) as u32).collect::<Vec<_>>();
        let noise = exact(&old, &new);
        assert!(noise.coarse && !noise.edits.is_empty());
        assert!(started.elapsed().as_secs() < 60, "{:?}", started.elapsed());
    }

    #[test]
    fn running_out_of_time_shows_more_changes_and_stop_gives_no_result() {
        // Many separate parts with no anchors, each expensive.
        let mut random = Random(11);
        let old = (0..200_000).map(|at| if at % 5_000 == 0 { 10 + at as u32 } else { random.next(2) as u32 }).collect::<Vec<_>>();
        let new = (0..200_000).map(|at| if at % 5_000 == 0 { 10 + at as u32 } else { random.next(2) as u32 }).collect::<Vec<_>>();
        for allowed in [0, 1, 20, 200] {
            let mut asked = 0;
            let result = diff(&old, &new, 200_010, &mut || { asked += 1; if asked > allowed { Go::Hurry } else { Go::On } }).unwrap();
            assert!(result.coarse && !result.edits.is_empty());
            assert_valid(&old, &new, &result);
            let mut asked = 0;
            assert!(diff(&old, &new, 200_010, &mut || { asked += 1; if asked > allowed { Go::Stop } else { Go::On } }).is_none());
        }
    }
}
