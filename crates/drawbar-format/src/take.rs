//! Cut a recorded take into the strokes of a Nord piano library.
//!
//! A take is one WAV holding every note played. [`crate::wav`] reads it in any PCM or
//! float encoding and saves its regions and loops without touching the audio or any
//! chunk it does not own; [`resample`] brings it to the rate the instrument plays.
//!
//! [`plan`] runs the detectors in turn: [`detect`] finds each hit, its pitch and its
//! key-up, [`hum`] the take's mains hum so levels are measured against the floor
//! without it, [`layers`] assigns hits to notes and chooses each note's layers, and
//! [`cut`] places each hit's attack and release, and [`sustain`] its loop or fade,
//! found on the attack as [`clean`] leaves it. [`plan::Plan::regions`] and
//! [`plan::Plan::loops`] mark them as the build reads them, and the build cleans and
//! shapes each stroke from them.
//!
//! These are tuned heuristics over audio, not declarations of a file format, which is
//! why they sit outside [`crate::formats`].

pub mod build;
pub mod clean;
pub mod cut;
pub mod detect;
mod fft;
pub mod filter;
pub mod folder;
pub mod hum;
pub mod layers;
pub mod plan;
pub mod resample;
pub mod set;
pub mod sustain;

/// The most threads [`each`] runs at once.
pub(crate) const MOST_THREADS: usize = 8;

#[cfg(not(target_arch = "wasm32"))]
std::thread_local! {
    /// Whether this thread runs a job of [`each`], whose own jobs then share it.
    static IN_JOB: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What planning a take holds at most for each of its frames, its mono sum included, and
/// for each point of a [`hum::find`] tracking block's transform. Measured with a counting
/// allocator, one take at a time at 22 to 96 kHz and 5 to 120 s: each held less.
const PLANNING_BYTES_PER_FRAME: usize = 40;
const PLANNING_BYTES_PER_POINT: usize = 34;

/// The most the takes planned at once hold together, unless one alone holds more.
const PLANNING_BYTES: usize = 512 << 20;

/// How many takes are planned at once, the longest of them `frames` long and the
/// fastest `rate` Hz: up to eight, fewer where together they would hold more than half a
/// gigabyte.
pub fn at_once(frames: usize, rate: u32) -> usize {
    let each = (frames.saturating_mul(PLANNING_BYTES_PER_FRAME))
        .saturating_add(hum::block_points(rate).saturating_mul(PLANNING_BYTES_PER_POINT));
    (PLANNING_BYTES / each).clamp(1, MOST_THREADS)
}

/// How many tracking blocks of a take `frames` long at `rate` Hz [`hum::find`] transforms
/// at once: as many as fit in half a gigabyte beside the rest of what planning the take
/// holds.
pub(crate) fn blocks_at_once(frames: usize, rate: u32) -> usize {
    let held = frames.saturating_mul(PLANNING_BYTES_PER_FRAME);
    let block = hum::block_points(rate).saturating_mul(PLANNING_BYTES_PER_POINT);
    (PLANNING_BYTES.saturating_sub(held) / block).clamp(1, MOST_THREADS)
}

/// `job` of each of `0..n`, in order. Natively the jobs share up to [`MOST_THREADS`]
/// threads; in the browser, which has none, they run one after another. Each job's
/// result is the same either way.
pub(crate) fn each<T: Send>(n: usize, job: impl Fn(usize) -> T + Sync) -> Vec<T> {
    each_on(MOST_THREADS, n, job)
}

/// `job` of each of `0..n`, in order, on at most `most` threads, and one after another in
/// the browser or inside another such job, so threads never multiply.
pub fn each_on<T: Send>(most: usize, n: usize, job: impl Fn(usize) -> T + Sync) -> Vec<T> {
    #[cfg(target_arch = "wasm32")]
    let _ = most;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let threads = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(most)
            .min(n);
        if threads > 1 && !IN_JOB.get() {
            let job = &job;
            let mut done: Vec<(usize, T)> = std::thread::scope(|scope| {
                let workers: Vec<_> = (0..threads)
                    .map(|first| {
                        scope.spawn(move || {
                            IN_JOB.set(true);
                            (first..n)
                                .step_by(threads)
                                .map(|i| (i, job(i)))
                                .collect::<Vec<_>>()
                        })
                    })
                    .collect();
                workers
                    .into_iter()
                    .flat_map(|worker| worker.join().expect("a take job panicked"))
                    .collect()
            });
            done.sort_by_key(|&(i, _)| i);
            return done.into_iter().map(|(_, result)| result).collect();
        }
    }
    (0..n).map(job).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_job_s_result_comes_back_in_order() {
        assert_eq!(
            super::each(37, |i| i * i),
            (0..37).map(|i| i * i).collect::<Vec<_>>()
        );
        assert_eq!(super::each(0, |i| i), Vec::<usize>::new());
    }

    #[test]
    fn jobs_inside_a_job_share_its_thread() {
        let shared = super::each(4, |_| {
            let outer = std::thread::current().id();
            super::each(4, |_| std::thread::current().id() == outer)
        });
        let alone = std::thread::available_parallelism().map_or(1, usize::from) == 1;
        assert!(alone || shared.into_iter().flatten().all(|same| same));
    }

    #[test]
    fn takes_of_16_bit_mono_are_planned_few_enough_at_once_to_hold_half_a_gigabyte() {
        let frames_of = |mib: usize| (mib << 20) / 2;
        // A 44.1 kHz tracking block is 2 Mi points: 68 MiB.
        // 0.5 Mi frames × 40 B + 68 MiB = 88 MiB a take: 5 fit.
        assert_eq!(super::at_once(frames_of(1), 44_100), 5);
        // 4 Mi frames × 40 B + 68 MiB = 228 MiB a take: 2 fit.
        assert_eq!(super::at_once(frames_of(8), 44_100), 2);
        // A 96 kHz block is 4 Mi points: 136 MiB. 0.5 Mi frames make 156 MiB: 3 fit.
        assert_eq!(super::at_once(frames_of(1), 96_000), 3);
        assert_eq!(
            super::at_once(frames_of(32), 44_100),
            1,
            "one runs, whatever it holds"
        );
        assert_eq!(super::at_once(0, 0), super::MOST_THREADS);
        assert_eq!(super::at_once(usize::MAX, u32::MAX), 1);
    }

    /// A header may state any rate: 134_217_728 Hz overflowed a 32-bit count.
    #[test]
    fn any_rate_a_header_states_counts_its_hum_blocks() {
        for rate in [134_217_728, u32::MAX] {
            assert!(super::hum::block_points(rate) > 0, "{rate}");
            assert_eq!(super::at_once(0, rate), 1, "{rate}");
        }
    }

    #[test]
    fn a_take_s_hum_blocks_are_transformed_few_enough_at_once_to_hold_half_a_gigabyte() {
        // A 44.1 kHz block is 2 Mi points: 68 MiB, 7 in 512 MiB.
        assert_eq!(super::blocks_at_once(0, 44_100), 7);
        // A 96 kHz block is 4 Mi points: 136 MiB, 3 in 512 MiB.
        assert_eq!(super::blocks_at_once(0, 96_000), 3);
        // 5 Mi frames × 40 B = 200 MiB held beside them: 312 MiB, 4 blocks.
        assert_eq!(super::blocks_at_once(5 << 20, 44_100), 4);
        assert_eq!(super::blocks_at_once(usize::MAX, u32::MAX), 1);
    }
}
