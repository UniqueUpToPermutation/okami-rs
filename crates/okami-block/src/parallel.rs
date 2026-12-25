//! The pool that runs every phased workstream's **Parallel** phase:
//! rayon's global one (design §3a, decision 33). Nothing has to turn it
//! on: [`Workstream::step`](crate::Workstream::step) hands the Parallel
//! phase to it whenever there's something to run in parallel.

/// Size the pool (`None`: rayon's default, one thread per core; engines
/// pass [`default_parallel_threads`] instead) and name its threads
/// `okami:parallel#N`. Only the first call in a process can do it, and only
/// before anything used the pool; later calls return why not, and the
/// pool keeps its size. Optional: without it, rayon makes the pool the
/// first time a Parallel phase runs, one thread per core.
///
/// **Without threads** (the browser) it does nothing, on purpose: rayon then
/// runs everything on the current thread, but only if nobody sized its
/// pool. Trying would fail, use up its one initialisation, and make the
/// next use of the pool panic.
pub fn configure_parallel_pool(threads: Option<usize>) -> Result<(), String> {
    if cfg!(target_arch = "wasm32") {
        return Ok(());
    }
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads.unwrap_or(0)) // 0: rayon's default, one per core
        .thread_name(|i| format!("okami:parallel#{i}"))
        .build_global()
        .map_err(|err| format!("the parallel pool is already running ({} threads): {err}", parallel_threads()))
}

/// The pool's size when nothing sets it: every thread the machine can run
/// at once, less one per workstream with a compute-heavy thread of its own
/// (`heavy`: [`Engine::heavy_threads`](crate::Engine::heavy_threads), e.g.
/// the audio callback's), so those never compete with the pool. At least 1.
pub fn default_parallel_threads(heavy: usize) -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    cores.saturating_sub(heavy).max(1)
}

/// How many threads the pool has (making it, if nothing has yet).
pub fn parallel_threads() -> usize {
    rayon::current_num_threads()
}
