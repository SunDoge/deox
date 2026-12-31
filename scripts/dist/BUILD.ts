// Evaluated in the staging directory. Cargo has already selected the exact
// native worker for this build.
import { archive } from "anvix/package";

archive({
  name: "deox",
  format: "tar.gz",
  prefix: "deox",
  files: {
    "bin/deox": "deox",
    "bin/deox-bindgen": "deox-bindgen",
    "libexec/deox/deox-llc": "deox-llc",
    "README.md": "README.md",
    "VERSION": "VERSION",
    "LICENSE": "LICENSE",
    "CHANGELOG.md": "CHANGELOG.md",
    "examples/hello.dx": "hello.dx",
    "THIRD_PARTY.txt": "THIRD_PARTY.txt",
  },
});
