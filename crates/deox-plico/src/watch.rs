//! Watch Deox sources, not Cargo packages. The Plico loader watches only the
//! final rename. Edits arriving during a compile supersede that build.
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc::{self, Receiver},
    thread,
    time::Instant,
};

pub struct Sources {
    watch: Option<RecommendedWatcher>,
    changes: Receiver<()>,
    command: Command,
    staging: PathBuf,
    module: PathBuf,
}

impl Sources {
    pub fn prepare(module: &Path) -> Result<Option<Self>, String> {
        let Some(app) = env::var_os("DEOX_APP") else {
            return Ok(None); // Open an independently compiled module.
        };
        let (send, changes) = mpsc::sync_channel(1);
        let mut watch =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| match event {
                Ok(event)
                    if !event.kind.is_access()
                        && event.paths.iter().any(|p| {
                            p.extension().is_some_and(|s| s == "dx") || p.ends_with("deox.toml")
                        }) =>
                {
                    let _ = send.try_send(());
                }
                Err(error) => eprintln!("Deox file watch failed: {error}"),
                _ => {}
            })
            .map_err(|e| e.to_string())?;
        let dirs = env::var_os("DEOX_PLICO_WATCH").ok_or("missing DEOX_PLICO_WATCH")?;
        for dir in env::split_paths(&dirs) {
            watch
                .watch(&dir, RecursiveMode::Recursive)
                .map_err(|e| format!("{}: {e}", dir.display()))?;
        }

        let staging = module.with_extension("part");
        let mut command = Command::new(env::var_os("DEOX").unwrap_or_else(|| "deox".into()));
        command
            .arg("build")
            .arg(app)
            .args(["--emit", "wasm", "--link"])
            .arg(env::var_os("DEOX_PLICO_BUFFERS").ok_or("missing DEOX_PLICO_BUFFERS")?)
            .arg("--cache-dir")
            .arg(module.with_extension("cache"))
            .arg("-o")
            .arg(&staging);
        let mut sources = Self {
            watch: Some(watch),
            changes,
            command,
            staging,
            module: module.into(),
        };
        sources.compile().map_err(|e| e.to_string())?;
        Ok(Some(sources))
    }

    fn compile(&mut self) -> io::Result<()> {
        loop {
            let start = Instant::now();
            let status = self.command.status()?;
            if self.changes.try_recv().is_ok() {
                continue;
            }
            if !status.success() {
                return Err(io::Error::other(format!("compiler exited with {status}")));
            }
            fs::rename(&self.staging, &self.module)?;
            if env::var_os("DEOX_PLICO_TRACE").is_some() {
                println!("PLICO_BUILT {:.3}", start.elapsed().as_secs_f64() * 1000.);
            }
            return Ok(());
        }
    }

    pub fn run(mut self) -> io::Result<RecommendedWatcher> {
        // Keep the watcher with the window. Closing it disconnects the channel.
        let watch = self.watch.take().unwrap();
        thread::Builder::new()
            .name("deox-build".into())
            .spawn(move || {
                while self.changes.recv().is_ok() {
                    if let Err(error) = self.compile() {
                        eprintln!("Deox build failed: {error}. Keeping the current window.");
                    }
                }
            })?;
        Ok(watch)
    }
}
