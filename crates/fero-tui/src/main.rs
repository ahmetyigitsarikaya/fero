//! Main binary entrypoint for `fero`.

mod app;
mod cli_commands;
mod cli_dispatch;
mod commands;
mod headless;
mod input;

fn main() -> anyhow::Result<()> {
    let builder = std::thread::Builder::new()
        .name("fero-main".into())
        .stack_size(8 * 1024 * 1024);
    let handle = builder
        .spawn(|| {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(8 * 1024 * 1024)
                .build()?;
            rt.block_on(cli_dispatch::async_main())
        })
        .map_err(|e| anyhow::anyhow!("failed to spawn main thread: {e}"))?;
    match handle.join() {
        Ok(res) => res,
        Err(_) => anyhow::bail!("fero main thread panicked"),
    }
}
