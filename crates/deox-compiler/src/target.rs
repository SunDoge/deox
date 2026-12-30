//! Little-endian targets. Pointer-sized integers follow the target, not the host.
use crate::syntax::{Ty, Types};

#[derive(Clone, Copy, Debug)]
pub struct TargetLayout {
    pub pointer_bytes: usize,
    pub pointer_align: usize,
    pub word: &'static str,
    pub usize_max: u64,
}
impl Types {
    pub fn layout(&self) -> TargetLayout {
        self.target.unwrap_or(HOST).layout()
    }
}

#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct Target {
    pub zig: &'static str,
    pub rust: &'static str,
    pub llvm: &'static str,
}

pub const HOST: Target = Target {
    zig: "x86_64-linux-gnu",
    rust: "x86_64-unknown-linux-gnu",
    llvm: "x86_64-unknown-linux-gnu",
};
pub const TARGETS: &[Target] = &[
    HOST,
    Target {
        zig: "wasm32-wasi",
        rust: "wasm32-wasip1",
        llvm: "wasm32-unknown-wasi",
    },
    Target {
        zig: "wasm32-freestanding",
        rust: "wasm32-unknown-unknown",
        llvm: "wasm32-unknown-unknown",
    },
    Target {
        zig: "x86_64-linux-musl",
        rust: "x86_64-unknown-linux-musl",
        llvm: "x86_64-unknown-linux-musl",
    },
    Target {
        zig: "aarch64-linux-gnu",
        rust: "aarch64-unknown-linux-gnu",
        llvm: "aarch64-unknown-linux-gnu",
    },
    Target {
        zig: "aarch64-linux-musl",
        rust: "aarch64-unknown-linux-musl",
        llvm: "aarch64-unknown-linux-musl",
    },
    Target {
        zig: "riscv64-linux-gnu",
        rust: "riscv64gc-unknown-linux-gnu",
        llvm: "riscv64-unknown-linux-gnu",
    },
    Target {
        zig: "riscv64-linux-musl",
        rust: "riscv64gc-unknown-linux-musl",
        llvm: "riscv64-unknown-linux-musl",
    },
    Target {
        zig: "x86_64-windows-gnu",
        rust: "x86_64-pc-windows-gnu",
        llvm: "x86_64-w64-windows-gnu",
    },
    Target {
        zig: "aarch64-windows-gnu",
        rust: "aarch64-pc-windows-gnullvm",
        llvm: "aarch64-w64-windows-gnu",
    },
    Target {
        zig: "x86_64-macos",
        rust: "x86_64-apple-darwin",
        llvm: "x86_64-apple-macosx",
    },
    Target {
        zig: "aarch64-macos",
        rust: "aarch64-apple-darwin",
        llvm: "arm64-apple-macosx",
    },
];

impl Target {
    pub(crate) fn property(self, name: &str) -> Option<bool> {
        Some(match name {
            "linux" => self.linux(),
            "windows" => self.windows(),
            "macos" => self.macos(),
            "wasm" => self.wasm(),
            "web" => self.web(),
            "wasi" => self.zig == "wasm32-wasi",
            "aarch64" => self.zig.starts_with("aarch64-"),
            "riscv64" => self.zig.starts_with("riscv64-"),
            "x86_64" => self.zig.starts_with("x86_64-"),
            _ => return None,
        })
    }
    pub fn wasm(self) -> bool {
        self.zig.starts_with("wasm32-")
    }
    pub fn web(self) -> bool {
        self.zig == "wasm32-freestanding"
    }
    pub fn layout(self) -> TargetLayout {
        if self.wasm() {
            TargetLayout {
                pointer_bytes: 4,
                pointer_align: 4,
                word: "i32",
                usize_max: u32::MAX as u64,
            }
        } else {
            TargetLayout {
                pointer_bytes: 8,
                pointer_align: 8,
                word: "i64",
                usize_max: u64::MAX,
            }
        }
    }
    pub fn parse(name: &str) -> Result<Self, String> {
        let name = match name {
            "x86_64-pc-windows-gnullvm" => "x86_64-windows-gnu",
            "arm64-macos" => "aarch64-macos",
            _ => name,
        };
        TARGETS
            .iter()
            .copied()
            .find(|t| [t.zig, t.rust, t.llvm].contains(&name))
            .ok_or_else(|| {
                format!("unsupported target '{name}'. Run 'deox targets' for supported targets")
            })
    }
    pub fn windows(self) -> bool {
        self.zig.contains("-windows-")
    }
    pub fn macos(self) -> bool {
        self.zig.ends_with("-macos")
    }
    pub fn linux(self) -> bool {
        self.zig.contains("-linux-")
    }

    // Match the caller/callee integer extension contract of the C frontend.
    pub(crate) fn extension(self, t: Ty) -> Option<&'static str> {
        match t {
            Ty::I32 | Ty::U32 if self.zig.starts_with("riscv64-") => Some("signext"),
            _ if self.zig.starts_with("aarch64-") && !self.macos() => None,
            Ty::Bool => Some("zeroext"),
            _ if self.windows() => None,
            Ty::I8 | Ty::I16 => Some("signext"),
            Ty::U8 | Ty::U16 => Some("zeroext"),
            _ => None,
        }
    }
}
