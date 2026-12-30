//! Targets sharing Deox's little-endian 64-bit pointer and scalar layout.
use crate::syntax::Ty;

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
                format!(
                    "unsupported target '{name}'. Run 'deox targets' for supported 64-bit targets"
                )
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
            Ty::I32 if self.zig.starts_with("riscv64-") => Some("signext"),
            Ty::Bool | Ty::U8 if self.zig.starts_with("aarch64-") && !self.macos() => None,
            Ty::U8 if self.windows() => None,
            Ty::Bool | Ty::U8 => Some("zeroext"),
            _ => None,
        }
    }
}
