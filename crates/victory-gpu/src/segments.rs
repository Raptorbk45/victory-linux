//! The order of a submission's sends over the host's two queues (graphics
//! and compute), as a plan of executes, waits and signals: pure, testable
//! without a card (`runs/opus-f2-compute-queue.md` §4.3-4.4, §5.1).
#![cfg_attr(not(windows), allow(dead_code))]

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Q { Gfx = 0, Compute = 1 }

impl Q {
    pub(crate) fn other(self) -> Q { match self { Q::Gfx => Q::Compute, Q::Compute => Q::Gfx } }
    pub(crate) fn index(self) -> usize { self as usize }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum F { Main(Q), Handoff(Q) }

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum Op {
    Wait { on: Q, fence: F, value: u64 },
    Exec { on: Q, from: usize, to: usize },
    Signal { on: Q, fence: F, value: u64 },
}

pub(crate) struct Plan<'a> {
    /// The queue of each list in the submission, in order.
    pub kinds: &'a [Q],
    /// Indices where another ExecuteCommandLists begins (parts, JOINS).
    pub cuts: &'a [usize],
    /// Something of ours already ran on Gfx for this submission (card_before).
    pub gfx_ahead: bool,
    /// Before everything: Main(.0) >= .1.
    pub cross: Option<(Q, u64)>,
    /// Serial mode: last_work per queue ([Gfx, Compute]).
    pub serial: Option<[u64; 2]>,
    /// This submission's number: both Main fences get it at the end.
    pub seq: u64,
    /// The compute queue exists.
    pub compute: bool,
}

/// `VICTORY_COMPUTE_QUEUE`'s value.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode { Off, On, Serial }

pub(crate) fn mode_of(value: Option<&str>) -> Mode {
    match value { Some("1") => Mode::On, Some("serial") => Mode::Serial, _ => Mode::Off }
}

/// The edges of a submission's parts: `0`, each increasing cut within
/// `len`, then `len` (empty ranges are dropped later).
fn cut_edges(len: usize, cuts: &[usize]) -> Vec<usize> {
    let mut edges = Vec::with_capacity(cuts.len() + 2);
    edges.push(0);
    let mut last = 0;
    for &cut in cuts {
        // ("cada cut en orden": out-of-order or past-the-end cuts are ignored.)
        if cut > last && cut <= len {
            edges.push(cut);
            last = cut;
        }
    }
    if len > last {
        edges.push(len);
    }
    edges
}

/// `(from, to)` ranges between consecutive edges, empty ranges dropped.
fn ranges(edges: Vec<usize>) -> Vec<(usize, usize)> {
    edges
        .windows(2)
        .map(|w| (w[0], w[1]))
        .filter(|&(from, to)| from < to)
        .collect()
}

/// The parts of a submission: edges of [`cut_edges`], empty ranges dropped.
fn parts(len: usize, cuts: &[usize]) -> Vec<(usize, usize)> {
    ranges(cut_edges(len, cuts))
}

/// Segment edges: the parts' cuts plus every change of queue.
fn segment_edges(p: &Plan) -> Vec<usize> {
    let len = p.kinds.len();
    let mut edges = cut_edges(len, p.cuts);
    for i in 1..len {
        if p.kinds[i] != p.kinds[i - 1] {
            edges.push(i);
        }
    }
    edges.sort_unstable();
    edges.dedup();
    edges
}

pub(crate) fn plan(p: &Plan, handoff: &mut [u64; 2]) -> Vec<Op> {
    let mut ops = Vec::new();
    if !p.compute {
        // Without the compute queue everything is on Gfx and the result is
        // exactly today's: one Exec per part, then the one main signal.
        debug_assert!(p.kinds.iter().all(|&k| k == Q::Gfx));
        for (from, to) in parts(p.kinds.len(), p.cuts) {
            ops.push(Op::Exec { on: Q::Gfx, from, to });
        }
        ops.push(Op::Signal { on: Q::Gfx, fence: F::Main(Q::Gfx), value: p.seq });
        return ops;
    }
    let first = p.kinds.first().copied().unwrap_or(Q::Gfx);
    // a. Something of ours already ran on Gfx (card_before) and the first
    // list is a compute one: a handoff Gfx -> Compute.
    if p.gfx_ahead && first == Q::Compute {
        handoff[0] += 1;
        let value = handoff[0];
        ops.push(Op::Signal { on: Q::Gfx, fence: F::Handoff(Q::Gfx), value });
        ops.push(Op::Wait { on: Q::Compute, fence: F::Handoff(Q::Gfx), value });
    }
    // b. A value wait that passed without its value already in memory: this
    // part waits for everything sent to the other queue.
    if let Some((o, v)) = p.cross {
        if v > 0 && o != first {
            ops.push(Op::Wait { on: first, fence: F::Main(o), value: v });
        }
    }
    // c. Serial mode: the first part waits for everything sent to the other
    // queue (a total order between the queues).
    if let Some(l) = p.serial {
        let other = first.other();
        if l[other.index()] > 0 {
            ops.push(Op::Wait { on: first, fence: F::Main(other), value: l[other.index()] });
        }
    }
    // Segments: maximal runs of one queue, split also at each cut.
    let mut prev: Option<Q> = None;
    for (from, to) in ranges(segment_edges(p)) {
        let q = p.kinds[from];
        if let Some(a) = prev {
            if a != q {
                handoff[a.index()] += 1;
                let value = handoff[a.index()];
                ops.push(Op::Signal { on: a, fence: F::Handoff(a), value });
                ops.push(Op::Wait { on: q, fence: F::Handoff(a), value });
            }
        }
        ops.push(Op::Exec { on: q, from, to });
        prev = Some(q);
    }
    // Both main fences get this submission's number.
    ops.push(Op::Signal { on: Q::Gfx, fence: F::Main(Q::Gfx), value: p.seq });
    ops.push(Op::Signal { on: Q::Compute, fence: F::Main(Q::Compute), value: p.seq });
    ops
}

/// The wait before a submission whose first list runs on `first` (§4.4):
/// everything sent to the other queue — by anyone (`cross`: a value wait
/// passed without its value in memory, or a present) or by the same title
/// queue (`own`: a title queue runs in order). None if nothing was sent there.
pub(crate) fn wait_for(first: Q, global: [u64; 2], own: [u64; 2], cross: bool) -> Option<(Q, u64)> {
    let o = first.other();
    let v = if cross { global[o.index()] } else { own[o.index()] };
    (v > 0).then_some((o, v))
}

/// The queues a plan executes lists on: [Gfx, Compute].
pub(crate) fn worked(ops: &[Op]) -> [bool; 2] {
    let mut w = [false; 2];
    for op in ops {
        if let Op::Exec { on, .. } = op {
            w[on.index()] = true;
        }
    }
    w
}

/// Title queues (by address) marked to wait for the other host queue at
/// their next submission (`queue/behind.rs`).
pub(crate) struct Marks(Vec<usize>);

impl Marks {
    pub(crate) const fn new() -> Self { Marks(Vec::new()) }
    pub(crate) fn mark(&mut self, queue: usize) {
        if !self.0.contains(&queue) { self.0.push(queue); }
    }
    /// Whether `queue` was marked; the mark goes.
    pub(crate) fn take(&mut self, queue: usize) -> bool {
        match self.0.iter().position(|&q| q == queue) {
            Some(at) => { self.0.swap_remove(at); true }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exec(on: Q, from: usize, to: usize) -> Op {
        Op::Exec { on, from, to }
    }
    fn sig(on: Q, fence: F, value: u64) -> Op {
        Op::Signal { on, fence, value }
    }
    fn wait(on: Q, fence: F, value: u64) -> Op {
        Op::Wait { on, fence, value }
    }
    fn main_sig(q: Q, seq: u64) -> Op {
        sig(q, F::Main(q), seq)
    }
    fn no_waits(ops: &[Op]) -> bool {
        !ops.iter().any(|o| matches!(o, Op::Wait { .. }))
    }
    fn planned(kinds: &[Q], cuts: &[usize], compute: bool) -> Vec<Op> {
        let p = Plan {
            kinds,
            cuts,
            gfx_ahead: false,
            cross: None,
            serial: None,
            seq: 3,
            compute,
        };
        plan(&p, &mut [0; 2])
    }

    #[test]
    fn all_gfx_with_cuts_is_todays_send() {
        let ops = planned(&[Q::Gfx; 5], &[2, 4], false);
        assert_eq!(
            ops,
            vec![
                exec(Q::Gfx, 0, 2),
                exec(Q::Gfx, 2, 4),
                exec(Q::Gfx, 4, 5),
                sig(Q::Gfx, F::Main(Q::Gfx), 3),
            ]
        );
    }

    #[test]
    fn cuts_at_edges_and_duplicates_make_no_empty_exec() {
        let ops = planned(&[Q::Gfx; 4], &[0, 0, 2, 2, 4, 9], false);
        assert_eq!(
            ops,
            vec![
                exec(Q::Gfx, 0, 2),
                exec(Q::Gfx, 2, 4),
                sig(Q::Gfx, F::Main(Q::Gfx), 3),
            ]
        );
    }

    #[test]
    fn all_gfx_with_compute_queue_keeps_the_execs_and_signals_both_mains() {
        let ops = planned(&[Q::Gfx; 5], &[2, 4], true);
        assert_eq!(
            ops,
            vec![
                exec(Q::Gfx, 0, 2),
                exec(Q::Gfx, 2, 4),
                exec(Q::Gfx, 4, 5),
                main_sig(Q::Gfx, 3),
                main_sig(Q::Compute, 3),
            ]
        );
    }

    #[test]
    fn compute_only() {
        let ops = planned(&[Q::Compute; 2], &[], true);
        assert_eq!(
            ops,
            vec![
                exec(Q::Compute, 0, 2),
                main_sig(Q::Gfx, 3),
                main_sig(Q::Compute, 3),
            ]
        );
    }

    #[test]
    fn gfx_prelude_then_compute_list_hands_off() {
        let ops = planned(&[Q::Gfx, Q::Compute], &[], true);
        assert_eq!(
            ops,
            vec![
                exec(Q::Gfx, 0, 1),
                sig(Q::Gfx, F::Handoff(Q::Gfx), 1),
                wait(Q::Compute, F::Handoff(Q::Gfx), 1),
                exec(Q::Compute, 1, 2),
                main_sig(Q::Gfx, 3),
                main_sig(Q::Compute, 3),
            ]
        );
    }

    #[test]
    fn compute_then_gfx_hands_off_the_compute_queue() {
        let ops = planned(&[Q::Compute, Q::Gfx], &[], true);
        assert_eq!(
            ops,
            vec![
                exec(Q::Compute, 0, 1),
                sig(Q::Compute, F::Handoff(Q::Compute), 1),
                wait(Q::Gfx, F::Handoff(Q::Compute), 1),
                exec(Q::Gfx, 1, 2),
                main_sig(Q::Gfx, 3),
                main_sig(Q::Compute, 3),
            ]
        );
    }

    #[test]
    fn gfx_ahead_hands_off_only_to_a_compute_first() {
        let p = Plan {
            kinds: &[Q::Compute],
            cuts: &[],
            gfx_ahead: true,
            cross: None,
            serial: None,
            seq: 3,
            compute: true,
        };
        let ops = plan(&p, &mut [0; 2]);
        assert_eq!(
            ops,
            vec![
                sig(Q::Gfx, F::Handoff(Q::Gfx), 1),
                wait(Q::Compute, F::Handoff(Q::Gfx), 1),
                exec(Q::Compute, 0, 1),
                main_sig(Q::Gfx, 3),
                main_sig(Q::Compute, 3),
            ]
        );
        let p = Plan {
            kinds: &[Q::Gfx],
            cuts: &[],
            gfx_ahead: true,
            cross: None,
            serial: None,
            seq: 3,
            compute: true,
        };
        let ops = plan(&p, &mut [0; 2]);
        assert_eq!(
            ops,
            vec![
                exec(Q::Gfx, 0, 1),
                main_sig(Q::Gfx, 3),
                main_sig(Q::Compute, 3),
            ]
        );
    }

    #[test]
    fn cross_waits_only_when_the_owner_differs() {
        // With the owner already first: no wait.
        let p = Plan {
            kinds: &[Q::Gfx],
            cuts: &[],
            gfx_ahead: false,
            cross: Some((Q::Gfx, 4)),
            serial: None,
            seq: 3,
            compute: true,
        };
        assert!(no_waits(&plan(&p, &mut [0; 2])));
        // Another queue with a value: a wait before everything.
        let p = Plan {
            kinds: &[Q::Gfx],
            cuts: &[],
            gfx_ahead: false,
            cross: Some((Q::Compute, 4)),
            serial: None,
            seq: 3,
            compute: true,
        };
        let ops = plan(&p, &mut [0; 2]);
        assert_eq!(ops[0], wait(Q::Gfx, F::Main(Q::Compute), 4));
        // A zero value: no wait.
        let p = Plan {
            kinds: &[Q::Gfx],
            cuts: &[],
            gfx_ahead: false,
            cross: Some((Q::Compute, 0)),
            serial: None,
            seq: 3,
            compute: true,
        };
        assert!(no_waits(&plan(&p, &mut [0; 2])));
    }

    #[test]
    fn serial_waits_for_the_other_queues_last_work() {
        let p = Plan {
            kinds: &[Q::Gfx],
            cuts: &[],
            gfx_ahead: false,
            cross: None,
            serial: Some([5, 7]),
            seq: 3,
            compute: true,
        };
        let ops = plan(&p, &mut [0; 2]);
        assert_eq!(ops[0], wait(Q::Gfx, F::Main(Q::Compute), 7));
        let p = Plan {
            kinds: &[Q::Gfx],
            cuts: &[],
            gfx_ahead: false,
            cross: None,
            serial: Some([5, 0]),
            seq: 3,
            compute: true,
        };
        assert!(no_waits(&plan(&p, &mut [0; 2])));
    }

    #[test]
    fn handoffs_are_monotonic_across_plans() {
        let mut handoff = [0u64; 2];
        let kinds = [Q::Gfx, Q::Compute, Q::Gfx];
        let p = Plan {
            kinds: &kinds,
            cuts: &[],
            gfx_ahead: false,
            cross: None,
            serial: None,
            seq: 1,
            compute: true,
        };
        plan(&p, &mut handoff);
        assert_eq!(handoff, [1, 1]);
        let p = Plan {
            kinds: &kinds,
            cuts: &[],
            gfx_ahead: false,
            cross: None,
            serial: None,
            seq: 2,
            compute: true,
        };
        let ops = plan(&p, &mut handoff);
        assert_eq!(handoff, [2, 2]);
        assert!(ops.iter().any(|o| *o == sig(Q::Gfx, F::Handoff(Q::Gfx), 2)));
    }

    #[test]
    fn without_compute_never_emits_the_compute_queue() {
        let p = Plan {
            kinds: &[Q::Gfx; 3],
            cuts: &[1],
            gfx_ahead: true,
            cross: Some((Q::Compute, 9)),
            serial: Some([5, 7]),
            seq: 4,
            compute: false,
        };
        let mut handoff = [0u64; 2];
        let ops = plan(&p, &mut handoff);
        assert!(ops.iter().all(|o| match o {
            Op::Exec { on, .. } | Op::Wait { on, .. } | Op::Signal { on, .. } => *on == Q::Gfx,
        }));
        assert_eq!(handoff, [0, 0]);
    }

    #[test]
    fn modes() {
        assert_eq!(
            [mode_of(None), mode_of(Some("0")), mode_of(Some("x"))],
            [Mode::Off; 3]
        );
        assert_eq!(mode_of(Some("1")), Mode::On);
        assert_eq!(mode_of(Some("serial")), Mode::Serial);
    }

    #[test]
    fn wait_for_picks_the_other_queue_and_cross_or_own() {
        assert_eq!(wait_for(Q::Gfx, [5, 7], [0, 2], true), Some((Q::Compute, 7)));
        assert_eq!(wait_for(Q::Gfx, [5, 7], [0, 2], false), Some((Q::Compute, 2)));
        assert_eq!(wait_for(Q::Compute, [5, 7], [3, 0], false), Some((Q::Gfx, 3)));
        assert_eq!(wait_for(Q::Compute, [0, 7], [0, 0], true), None);
    }

    #[test]
    fn worked_names_the_queues_with_an_exec() {
        let ops = planned(&[Q::Gfx, Q::Compute], &[], true);
        assert_eq!(worked(&ops), [true, true]);
        let ops = planned(&[Q::Gfx], &[], true);
        assert_eq!(worked(&ops), [true, false]);
    }

    #[test]
    fn marks_take_once() {
        let mut marks = Marks::new();
        marks.mark(1);
        marks.mark(1);
        assert!(marks.take(1));
        assert!(!marks.take(1));
        marks.mark(1);
        marks.mark(2);
        assert!(marks.take(2));
        assert!(marks.take(1));
    }

    #[test]
    fn round_trip_hands_off_both_ways() {
        let p = Plan {
            kinds: &[Q::Gfx, Q::Compute, Q::Compute, Q::Gfx],
            cuts: &[],
            gfx_ahead: false,
            cross: None,
            serial: None,
            seq: 9,
            compute: true,
        };
        let mut handoff = [0u64; 2];
        let ops = plan(&p, &mut handoff);
        assert_eq!(
            ops,
            vec![
                exec(Q::Gfx, 0, 1),
                sig(Q::Gfx, F::Handoff(Q::Gfx), 1),
                wait(Q::Compute, F::Handoff(Q::Gfx), 1),
                exec(Q::Compute, 1, 3),
                sig(Q::Compute, F::Handoff(Q::Compute), 1),
                wait(Q::Gfx, F::Handoff(Q::Compute), 1),
                exec(Q::Gfx, 3, 4),
                main_sig(Q::Gfx, 9),
                main_sig(Q::Compute, 9),
            ]
        );
        assert_eq!(handoff, [1, 1]);
    }

    #[test]
    fn compute_alone_waits_for_its_orders() {
        let cross = wait_for(Q::Compute, [0, 0], [3, 0], false);
        let p = Plan {
            kinds: &[Q::Compute],
            cuts: &[],
            gfx_ahead: false,
            cross,
            serial: None,
            seq: 5,
            compute: true,
        };
        let ops = plan(&p, &mut [0; 2]);
        assert_eq!(
            ops,
            vec![
                wait(Q::Compute, F::Main(Q::Gfx), 3),
                exec(Q::Compute, 0, 1),
                main_sig(Q::Gfx, 5),
                main_sig(Q::Compute, 5),
            ]
        );
    }

    #[test]
    fn present_waits_for_the_compute_sent() {
        let cross = wait_for(Q::Gfx, [10, 8], [0, 0], true);
        let p = Plan {
            kinds: &[Q::Gfx],
            cuts: &[],
            gfx_ahead: false,
            cross,
            serial: None,
            seq: 5,
            compute: true,
        };
        let ops = plan(&p, &mut [0; 2]);
        assert_eq!(
            ops,
            vec![
                wait(Q::Gfx, F::Main(Q::Compute), 8),
                exec(Q::Gfx, 0, 1),
                main_sig(Q::Gfx, 5),
                main_sig(Q::Compute, 5),
            ]
        );
    }
}
