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

/// The most threads [`each`] runs at once. Each tracking block of [`hum::find`] holds
/// [`HUM_BYTES`] while it runs.
pub(crate) const MOST_THREADS: usize = 8;

#[cfg(not(target_arch = "wasm32"))]
std::thread_local! {
    /// Whether this thread runs a job of [`each`], whose own jobs then share it.
    static IN_JOB: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// What planning a take holds for each of its frames: its mono sum, that highpassed and
/// that cleaned of hum, eight bytes a sample each.
const PLANNING_BYTES_PER_FRAME: usize = 24;

/// What a tracking block of [`hum::find`] holds while it runs, about.
const HUM_BYTES: usize = 40 << 20;

/// The most the takes planned at once hold together, unless one alone holds more.
const PLANNING_BYTES: usize = 512 << 20;

/// How many takes are planned at once, the longest of them `frames` long: up to
/// eight, fewer where together they would hold more than half a gigabyte.
pub fn at_once(frames: usize) -> usize {
    let each = (frames.saturating_mul(PLANNING_BYTES_PER_FRAME)).saturating_add(HUM_BYTES);
    (PLANNING_BYTES / each).clamp(1, MOST_THREADS)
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
        // 0.5 Mi frames × 24 B + 40 MiB = 52 MiB a take: 9 fit, and 8 run.
        assert_eq!(super::at_once(frames_of(1)), super::MOST_THREADS);
        // 4 Mi frames × 24 B + 40 MiB = 136 MiB a take: 3 fit.
        assert_eq!(super::at_once(frames_of(8)), 3);
        // 16 Mi frames × 24 B + 40 MiB = 424 MiB a take: 1 fits.
        assert_eq!(super::at_once(frames_of(32)), 1);
        assert_eq!(
            super::at_once(frames_of(300)),
            1,
            "one runs, whatever it holds"
        );
        assert_eq!(super::at_once(0), super::MOST_THREADS);
        assert_eq!(super::at_once(usize::MAX), 1);
    }
}
