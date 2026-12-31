# Deox portable distribution

Add the extracted bin directory to PATH. It contains deox and deox-bindgen.
The standard library is embedded. Checking source and formatting work without
a native toolchain. Building native executables requires Clang and a system
C development environment. Use Xcode command line tools on macOS or LLVM
and a Visual Studio developer shell on Windows.

    deox --version
    deox check examples/hello.dx
    deox build examples/hello.dx -o hello

On Windows use hello.exe for the output name. The executable prints
"Hello, Deox! 42". These packages use system Clang for debug and optimized
code generation. The Linux x86-64 function-cache worker and optional WebAssembly
component are not included.
