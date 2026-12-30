//! Development guest. Plico prepares new instances on its background loader.
use crate::frame::{CAPACITY, Frame};
use plico_wasm::{Module, Reloads};
use std::path::Path;
use wasmtime::{Config, Engine, OptLevel};

const ABI: u32 = 0x4458_0002;
pub struct Guest(Module);

impl Guest {
    fn load(engine: &Engine, path: &Path) -> Result<Self, String> {
        Module::load(engine, path, ABI, CAPACITY)
            .map(Self)
            .map_err(|e| format!("{e:#}"))
    }

    pub fn update(&mut self, action: u32, previous: &[u8]) -> Result<Frame, String> {
        let (bytes, _) = self
            .0
            .call_with(|input| {
                input[..4].copy_from_slice(&action.to_le_bytes());
                let len = 4 + previous.len();
                input[4..len].copy_from_slice(previous);
                Ok(len)
            })
            .map_err(|e| format!("{e:#}"))?;
        Frame::decode(bytes).map_err(String::from)
    }
}

pub struct Loader {
    sources: Option<crate::watch::Sources>,
    watcher: Option<notify::RecommendedWatcher>,
    engine: Engine,
    path: std::path::PathBuf,
    reloads: Option<Reloads<Guest>>,
}

impl Loader {
    pub fn new(path: std::path::PathBuf) -> Result<(Self, Guest), String> {
        let sources = crate::watch::Sources::prepare(&path)?;
        let mut config = Config::new();
        config
            .parallel_compilation(true)
            .cranelift_opt_level(OptLevel::None);
        let engine = Engine::new(&config).map_err(|e| format!("{e:#}"))?;
        let guest = Guest::load(&engine, &path)?;
        Ok((
            Self {
                engine,
                sources,
                watcher: None,
                path,
                reloads: None,
            },
            guest,
        ))
    }

    pub fn watch(&mut self, wake: plico_desktop::WakeCallback) {
        let engine = self.engine.clone();
        match Reloads::watch(
            self.path.clone(),
            move |path| {
                Guest::load(&engine, path)
                    .inspect_err(|error| eprintln!("Deox load failed: {error}"))
                    .ok()
            },
            move || wake(),
        ) {
            Ok(reloads) => {
                self.reloads = Some(reloads);
                if let Some(sources) = self.sources.take() {
                    match sources.run() {
                        Ok(watch) => self.watcher = Some(watch),
                        Err(error) => eprintln!("Deox compiler thread failed: {error}"),
                    }
                }
            }
            Err(error) => eprintln!("Deox module watch failed: {error}"),
        }
    }

    pub fn candidate(&self) -> Option<Guest> {
        self.reloads.as_ref()?.take_candidate()
    }
}
