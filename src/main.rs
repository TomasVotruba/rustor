/// Stack of every thread that walks a file: the walks recurse, a long chain of expressions nests deep.
const STACK_SIZE: usize = 256 * 1024 * 1024;

fn main() -> std::process::ExitCode {
    // the pool may already be built, then it keeps its own stack size
    let _ = rayon::ThreadPoolBuilder::new().stack_size(STACK_SIZE).build_global();

    match std::thread::Builder::new()
        .stack_size(STACK_SIZE)
        .spawn(rustor::cli::run)
    {
        Ok(handle) => handle.join().unwrap_or(std::process::ExitCode::FAILURE),
        Err(_) => rustor::cli::run(),
    }
}
