//! Opt-in, single-window, native scrolling probe. The renderer requests another
//! application update each time. These are update intervals, not display FPS.
use std::{
    cell::RefCell,
    time::{Duration, Instant},
};

const WARMUP: usize = 30;
const SAMPLES: usize = 240;
const STEP: usize = 2;
const LONG_RUN: usize = 1200;

fn cpu_seconds() -> f64 {
    let mut t = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: The OS writes the two timespec fields to an initialized stack value.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut t) };
    assert_eq!(rc, 0);
    t.tv_sec as f64 + t.tv_nsec as f64 / 1e9
}

#[derive(Default)]
struct Trace {
    ticks: Vec<Instant>,
    start_cpu: f64,
    high_row: usize,
    changed: usize,
    previous: usize,
    frame_id: Option<Duration>,
    recovery: bool,
    last_cpu: f64,
}

thread_local! {
    static TRACE:RefCell<Option<Trace>>=RefCell::new(
        std::env::var_os("SHUJING_LAB_MOTION").map(|_|Trace::default()));
}

pub fn observe(row: usize) {
    TRACE.with_borrow_mut(|s| {
        if let Some(trace) = s {
            trace.high_row = trace.high_row.max(row);
        }
    });
}

/// Repeat the same long scroll in one window, allowing it to go idle
/// between passes. A single delayed wakeup avoids repainting during the pause.
pub fn scheduled_row(now: Duration, scale: f32, wake: impl FnOnce(Duration)) -> Option<usize> {
    thread_local! {
        static PLAN: RefCell<Option<(usize, Duration)>> = RefCell::new(
            std::env::var_os("SHUJING_LAB_RECOVERY").map(|_| (0, Duration::from_secs(7)))
        );
    }
    PLAN.with_borrow_mut(|plan| {
        let Some((round, resume)) = plan else {
            return next_row(scale, Some(now));
        };
        if now < *resume {
            wake(*resume - now);
            return None;
        }
        if !resume.is_zero() {
            *round += 1;
            *resume = Duration::ZERO;
            eprintln!("[scroll] round={round}");
            TRACE.set(Some(Trace {
                recovery: true,
                ..Trace::default()
            }));
        }
        let top = next_row(scale, Some(now));
        if top.is_none() {
            if *round < 3 {
                let delay = Duration::from_secs(7);
                *resume = now + delay;
                wake(delay);
            } else {
                *plan = None;
            }
        }
        top
    })
}

/// CPUI can lay out a single frame more than once. Reuse that frame's target
/// on later passes, and count the frame only once.
pub fn next_row(scale: f32, frame_id: Option<Duration>) -> Option<usize> {
    TRACE.with_borrow_mut(|state| {
        let trace = state.as_mut()?;
        let i = trace.ticks.len();
        if frame_id.is_some() && frame_id == trace.frame_id {
            return Some((i - 1) * STEP);
        }
        trace.frame_id = frame_id;
        if i == WARMUP {
            trace.start_cpu = cpu_seconds();
            trace.last_cpu = trace.start_cpu;
        }
        if i > WARMUP && trace.high_row > trace.previous {
            trace.changed += 1;
        }
        trace.previous = trace.high_row;
        trace.ticks.push(Instant::now());
        let samples = if trace.recovery { LONG_RUN } else { SAMPLES };
        if trace.recovery && i > WARMUP && (i - WARMUP) % 60 == 0 {
            let current = cpu_seconds();
            let sec = (trace.ticks[i] - trace.ticks[i - 60]).as_secs_f64();
            eprintln!("[interval] updates={} seconds={sec:.4} cpu_pct={:.2}",
                i - WARMUP, (current - trace.last_cpu) * 100. / sec);
            trace.last_cpu = current;
        }
        if i < WARMUP + samples {
            return Some(i * STEP);
        }

        let cpu = cpu_seconds() - trace.start_cpu;
        let span = (trace.ticks[i] - trace.ticks[WARMUP]).as_secs_f64();
        let mut intervals: Vec<_> = trace.ticks[WARMUP..].windows(2)
            .map(|w| w[1] - w[0]).collect();
        intervals.sort();
        let pct = |pct: usize| intervals[(pct * samples).div_ceil(100) - 1].as_secs_f64() * 1e3;
        let late = intervals.iter().filter(|&&d| d > Duration::from_millis(25)).count();
        eprintln!("[motion] scale={scale} samples={samples} advanced={} last={} hz={:.1} p50_ms={:.2} p95_ms={:.2} over25={} cpu_percent={:.1} cpu_ms_per_update={:.2}",
            trace.changed, trace.high_row, samples as f64 / span, pct(50), pct(95),
            late, cpu / span * 100., cpu * 1e3 / samples as f64);
        *state = None;
        None
    })
}
