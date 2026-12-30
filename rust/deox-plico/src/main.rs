mod frame;
#[cfg(feature = "dev-host")]
mod guest;
#[cfg(not(feature = "dev-host"))]
#[path = "native.rs"]
mod guest;
#[cfg(feature = "dev-host")]
mod watch;

use frame::Frame;
use guest::Guest;
use plico_tree::prelude::*;
#[cfg(feature = "preview")]
use std::env;
use std::error::Error;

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
    fn new() -> Result<Self, String> {
        #[cfg(feature = "dev-host")]
        let (loader, mut guest) = guest::Loader::new(
            env::var_os("PLICO_WASM_MODULE")
                .ok_or("set PLICO_WASM_MODULE to the compiled .wasm file")?
                .into(),
        )?;
        #[cfg(not(feature = "dev-host"))]
        let mut guest = Guest::new();
        let frame = guest.update(0, &[])?;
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
        self.frame.show(ui, &mut self.pending);
        #[cfg(feature = "preview")]
        if self.changed && self.trace {
            self.frame.trace();
        }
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

fn main() -> Result<(), Box<dyn Error>> {
    let view = Application::new()?;
    #[cfg(feature = "preview")]
    if let Some(path) = env::var_os("DEOX_PLICO_CAPTURE") {
        let scenario = match env::var_os("DEOX_PLICO_SCENARIO") {
            Some(path) => plico_desktop::PreviewScenario::<()>::load(path)?,
            None => plico_desktop::PreviewScenario::<()> {
                viewport: plico_desktop::PreviewViewport {
                    width: 640,
                    height: 480,
                    scale: 1.,
                },
                ..Default::default()
            },
        };
        scenario.render_tree(|()| view)?.write_png(path)?;
        return Ok(());
    }
    plico_desktop::run_tree_with_services(
        view,
        plico_desktop::WindowOptions::titled("Deox · Plico", 640, 480).min_inner_size(560, 440),
        plico_desktop::DesktopServices::interactive(),
    )?;
    Ok(())
}
