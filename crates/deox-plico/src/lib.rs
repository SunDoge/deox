#[cfg(not(feature = "dev-host"))]
mod abi;
mod frame;
#[cfg(feature = "dev-host")]
mod guest;
#[cfg(not(feature = "dev-host"))]
#[path = "native.rs"]
mod guest;
#[cfg(all(feature = "preview", not(feature = "dev-host")))]
mod state;
#[cfg(all(feature = "preview", not(feature = "dev-host")))]
use state::State as Seed;
#[cfg(any(not(feature = "preview"), feature = "dev-host"))]
type Seed = ();
#[cfg(feature = "dev-host")]
mod watch;

use frame::Frame;
use guest::Guest;
use plico_tree::prelude::*;
#[cfg(feature = "preview")]
use std::env;
use std::error::Error;

#[cfg(feature = "dev-host")]
type Input = ();
#[cfg(not(feature = "dev-host"))]
type Input = Guest;

struct Application {
    guest: Guest,
    frame: Frame,
    pending: Option<u32>,
    #[cfg(feature = "dev-host")]
    loader: guest::Loader,
    #[cfg(feature = "preview")]
    trace: bool,
    changed: bool,
}

impl Application {
    fn new(_seed: Seed, _input: Input) -> Result<Self, String> {
        #[cfg(all(feature = "preview", not(feature = "dev-host")))]
        let initial = state::snapshot(&_input.keys, _seed)?;
        #[cfg(any(not(feature = "preview"), feature = "dev-host"))]
        let initial = [];
        #[cfg(feature = "dev-host")]
        let (loader, mut guest) = guest::Loader::new(
            env::var_os("PLICO_WASM_MODULE")
                .ok_or("set PLICO_WASM_MODULE to the compiled .wasm file")?
                .into(),
        )?;
        #[cfg(not(feature = "dev-host"))]
        let mut guest = _input;
        let frame = guest.update(0, &initial)?;
        Ok(Self {
            guest,
            frame,
            pending: None,
            #[cfg(feature = "dev-host")]
            loader,
            #[cfg(feature = "preview")]
            trace: env::var_os("DEOX_PLICO_TRACE").is_some(),
            changed: true,
        })
    }
}

impl TreeView for Application {
    fn show(&mut self, ui: &mut Ui<'_>) {
        #[cfg(feature = "preview")]
        if self.changed && self.trace {
            self.frame.show_traced(ui, &mut self.pending);
            self.changed = false;
            return;
        }
        self.frame.show(ui, &mut self.pending);
        self.changed = false;
    }

    // Only dispatch a click once Plico has accepted the declaration. A second
    // declaration then projects all affected labels together, including peers.
    fn commit_declaration(&mut self) -> bool {
        let Some(action) = self.pending.take() else {
            return false;
        };
        match self.guest.update(action, &self.frame.snapshot) {
            Ok(frame) => {
                self.frame = frame;
                self.changed = true;
                true
            }
            Err(error) => {
                eprintln!("Deox action {action} failed: {error}");
                false
            }
        }
    }

    fn discard_declaration(&mut self) {
        self.pending = None;
    }

    #[cfg(feature = "dev-host")]
    fn set_wake_callback(&mut self, wake: plico_desktop::WakeCallback) {
        self.loader.watch(wake);
    }

    #[cfg(feature = "dev-host")]
    fn poll_updates(&mut self) -> bool {
        let Some(mut next) = self.loader.candidate() else {
            return false;
        };
        match next.update(0, &self.frame.snapshot) {
            Ok(frame) => {
                self.guest = next;
                self.frame = frame;
                self.changed = true;
                true
            }
            Err(error) => {
                eprintln!("Deox reload rejected: {error}");
                false
            }
        }
    }
}

#[cfg(feature = "dev-host")]
pub fn watch() -> Result<(), Box<dyn Error>> {
    run(())
}

fn run(input: Input) -> Result<(), Box<dyn Error>> {
    #[cfg(feature = "preview")]
    if let Some(path) = env::var_os("DEOX_PLICO_CAPTURE") {
        let mut scenario = match env::var_os("DEOX_PLICO_SCENARIO") {
            Some(path) => plico_desktop::PreviewScenario::<Seed>::load(path)?,
            None => plico_desktop::PreviewScenario::<Seed> {
                viewport: plico_desktop::PreviewViewport {
                    width: 640,
                    height: 480,
                    scale: 1.,
                },
                ..Default::default()
            },
        };
        let view = Application::new(std::mem::take(&mut scenario.state), input)?;
        scenario.render_tree(|_| view)?.write_png(path)?;
        return Ok(());
    }
    let view = Application::new(Seed::default(), input)?;
    plico_desktop::run_tree_with_services(
        view,
        plico_desktop::WindowOptions::titled("Deox · Plico", 640, 480).min_inner_size(560, 440),
        plico_desktop::DesktopServices::interactive(),
    )?;
    Ok(())
}
