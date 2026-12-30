// Evaluated in the staging directory. Cargo has already selected the exact
// native workers and WASI runtime for this build.
import { archive } from "anvix/package";

archive({
  name: "deox",
  format: "tar.gz",
  prefix: "deox",
  files: {
    "bin/deox": "deox",
    "bin/deox-bindgen": "deox-bindgen",
    "libexec/deox/deox-llc": "deox-llc",
    "libexec/deox/deox-wasm": "deox-wasm",
    "libexec/deox/wasm-runtime.o": "wasm-runtime.o",
    "libexec/deox/crt1-command.o": "crt1-command.o",
    "libexec/deox/libc.a": "libc.a",
    "libexec/deox/libzigc.a": "libzigc.a",
    "libexec/deox/libcompiler_rt.a": "libcompiler_rt.a",
    "README.md": "README.md",
    "VERSION": "VERSION",
    "LICENSE": "LICENSE",
    "CHANGELOG.md": "CHANGELOG.md",
    "examples/hello.dx": "hello.dx",
    "THIRD_PARTY.txt": "THIRD_PARTY.txt",
  },
});
