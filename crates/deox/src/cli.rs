use std::path::PathBuf;
use usage_rs::{Args, Cli, Subcommands};

/// Compile Deox programs and libraries
#[derive(Cli)]
#[usage(bin = "deox", version, arg_required_else_help)]
pub struct Cli {
    #[usage(subcommand)]
    pub command: Command,
}

#[derive(Subcommands)]
pub enum Command {
    Build(Build),
    Init(Init),
    Run(Run),
    Size(Size),
    Fmt(Fmt),
    Check(Check),
    Query(Query),
    /// Serve lightweight code navigation over LSP on stdin/stdout
    Lsp,
    Test(Test),
    Clean(Clean),
    Cache(CacheCommand),
    Add(Add),
    Fetch(Fetch),
    Update(Update),
    /// List supported Zig and Rust targets
    Targets,
}

/// Inspect or reclaim automatic caches across projects
#[derive(Args)]
pub struct CacheCommand {
    /// stats, gc or clean
    pub action: String,
    /// Limit retained bytes after gc (e.g. 5GB or 512MiB)
    #[usage(long)]
    pub max_size: Option<String>,
}

/// Remove automatic build and test snapshots for one project
#[derive(Args)]
pub struct Clean {
    /// Project directory or source file (default current directory)
    pub path: Option<PathBuf>,
}

#[derive(Args, Default)]
pub struct Cache {
    /// Directory for explicit caches (disables automatic project snapshots)
    #[usage(long)]
    pub cache_dir: Option<PathBuf>,
    /// Skip reading and writing on-disk compiler caches for this invocation
    #[usage(long)]
    pub no_cache: bool,
}

/// Add and pin a Git dependency under a local import name
#[derive(Args)]
pub struct Add {
    pub package: String,
    /// Repository URL
    #[usage(long)]
    pub git: String,
    /// Use this tag instead of the remote HEAD
    #[usage(long)]
    pub tag: Option<String>,
    /// Track this branch on explicit updates
    #[usage(long)]
    pub branch: Option<String>,
    /// Pin a full commit ID
    #[usage(long)]
    pub rev: Option<String>,
    /// Package directory inside the repository
    #[usage(long)]
    pub subdir: Option<String>,
    /// Project manifest (default: nearest deox.toml)
    #[usage(long)]
    pub manifest_path: Option<PathBuf>,
}

#[derive(Args, Default)]
pub struct Policy {
    /// Require existing pins for all selected Git dependencies
    #[usage(long)]
    pub locked: bool,
    /// Only use cached Git packages, without contacting remotes
    #[usage(long)]
    pub offline: bool,
}

/// Download and pin all declared Git dependencies, including transitive ones
#[derive(Args)]
pub struct Fetch {
    /// Project manifest (default: nearest deox.toml)
    #[usage(long)]
    pub manifest_path: Option<PathBuf>,
    #[usage(flatten)]
    pub policy: Policy,
}

/// Refresh Git pins in deox.lock, optionally for one direct dependency
#[derive(Args)]
pub struct Update {
    /// Project manifest (default: nearest deox.toml)
    #[usage(long)]
    pub manifest_path: Option<PathBuf>,
    pub package: Option<String>,
}

/// Check types and report reference warnings
#[derive(Args)]
pub struct Check {
    /// Read the entry buffer from stdin, resolving imports relative to FILE
    #[usage(long)]
    pub stdin: bool,
    /// Write a JSON report with zero-based UTF-16 source ranges to stdout
    #[usage(long)]
    pub json: bool,
    #[usage(flatten)]
    pub policy: Policy,
    #[usage(flatten)]
    pub cache: Cache,
    /// Load std modules from this directory instead of the bundled snapshot
    #[usage(long)]
    pub std_dir: Option<PathBuf>,
    /// Check every body in the active build profile
    #[usage(long)]
    pub all: bool,
    /// Select build::debug or build::release (default debug)
    #[usage(long, choices("debug", "release"))]
    pub profile: Option<String>,
    /// Check against the selected target layout
    #[usage(long)]
    pub target: Option<String>,
    pub file: String,
    /// Diagnose uses of conflicting direct borrows
    #[usage(long)]
    pub borrow: bool,
    /// Treat warnings as errors
    #[usage(long)]
    pub strict: bool,
    #[usage(long)]
    pub timings: bool,
    #[usage(long)]
    pub test_trace: bool,
}

/// Compile a program or library (native Debug projects build incrementally), emit bindings or IR
#[derive(Args, Default)]
pub struct Build {
    #[usage(flatten)]
    pub policy: Policy,
    /// Load std modules from this directory instead of the bundled snapshot
    #[usage(long)]
    pub std_dir: Option<PathBuf>,
    /// Override build profile (default debug at -O0, release otherwise)
    #[usage(long, choices("debug", "release"))]
    pub profile: Option<String>,
    /// Zig or Rust target triple (see deox targets). Defaults to native
    #[usage(long)]
    pub target: Option<String>,
    /// Path to Zig for --target builds (default DEOX_ZIG or zig on PATH)
    #[usage(long)]
    pub zig: Option<PathBuf>,
    pub file: String,
    /// Destination file
    #[usage(short = 'o', long)]
    pub output: Option<PathBuf>,
    /// Optimization level (0, 2, s or z)
    #[usage(short = 'O', choices("0", "2", "s", "z"))]
    pub level: Option<String>,
    /// Maximum LLVM units for a native -O2 executable (1–24, 1 keeps a single module)
    #[usage(long)]
    pub codegen_units: Option<usize>,
    /// Output format
    #[usage(long, value_enum)]
    pub emit: Option<Emit>,
    /// Also write Rust declarations from the same native library build
    #[usage(long)]
    pub rust_bindings: Option<PathBuf>,
    /// Also write a C/C++ header for exported functions
    #[usage(long)]
    pub c_header: Option<PathBuf>,
    #[usage(flatten)]
    pub libraries: Libraries,
    /// Instrument an executable with runtime diagnostics
    #[usage(long, value_enum)]
    pub sanitize: Option<Sanitize>,
    /// Code generation backend
    #[usage(long, value_enum)]
    pub backend: Option<crate::backend::Backend>,
    #[usage(flatten)]
    pub cache: Cache,
    /// Cache native debug objects per function (requires --cache-dir)
    #[usage(long)]
    pub function_cache: bool,
    #[usage(long)]
    pub timings: bool,
    #[usage(long)]
    pub test_trace: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, usage_rs::ValueEnum)]
pub enum Emit {
    Exe,
    Wasm,
    Js,
    Ts,
    Obj,
    Staticlib,
    Cdylib,
    CHeader,
    Rust,
    LlvmIr,
    Mir,
}

#[derive(Clone, Copy, PartialEq, Eq, usage_rs::ValueEnum)]
pub enum Sanitize {
    Address,
    Leak,
    Memory,
    Thread,
    /// Lifetime plus null and alignment checks with UBSan for runtime C code
    Undefined,
    Lifetime,
    Borrow,
    /// Address, leak and Deox lifetime checks
    All,
}
impl Sanitize {
    pub fn lifetime(self) -> bool {
        matches!(
            self,
            Self::Lifetime | Self::Borrow | Self::Undefined | Self::All
        )
    }
}

/// Compile and run native unit tests from this file and its local imports (incremental in Debug)
#[derive(Args)]
pub struct Test {
    #[usage(flatten)]
    pub policy: Policy,
    /// Load std modules from this directory instead of the bundled snapshot
    #[usage(long)]
    pub std_dir: Option<PathBuf>,
    pub file: String,
    /// Only run tests whose qualified names contain this substring
    #[usage(long)]
    pub filter: Option<String>,
    /// Print matching tests without compiling or running them
    #[usage(long)]
    pub list: bool,
    /// Select build::debug or build::release
    #[usage(long, choices("debug", "release"))]
    pub profile: Option<String>,
    #[usage(flatten)]
    pub cache: Cache,
    /// Cache native debug objects per function (requires --cache-dir)
    #[usage(long)]
    pub function_cache: bool,
    /// Instrument test executables
    #[usage(long, value_enum)]
    pub sanitize: Option<Sanitize>,
    #[usage(flatten)]
    pub libraries: Libraries,
    #[usage(long)]
    pub timings: bool,
}

#[derive(Args, Clone, Default)]
pub struct Libraries {
    /// Link a native object or library by file path (repeatable)
    #[usage(long)]
    pub link: Vec<PathBuf>,
    /// Search a directory for native libraries (repeatable)
    #[usage(short = 'L', long)]
    pub lib_dir: Vec<PathBuf>,
    /// Link a library by name, for example -l z (repeatable)
    #[usage(short = 'l', long)]
    pub lib: Vec<String>,
    /// Link a macOS framework by name (repeatable)
    #[usage(long)]
    pub framework: Vec<String>,
    /// Search a directory for macOS frameworks (repeatable)
    #[usage(short = 'F', long)]
    pub framework_dir: Vec<PathBuf>,
}

impl Libraries {
    pub fn is_empty(&self) -> bool {
        self.link.is_empty()
            && self.lib_dir.is_empty()
            && self.lib.is_empty()
            && self.framework.is_empty()
            && self.framework_dir.is_empty()
    }
}

/// Format Deox source files (defaults to the current directory)
#[derive(Args)]
pub struct Fmt {
    /// List files that would change and exit unsuccessfully
    #[usage(long)]
    pub check: bool,
    /// Read source from stdin and write formatted text to stdout
    #[usage(long)]
    pub stdin: bool,
    /// Files or directories to format
    pub paths: Vec<PathBuf>,
}

/// Inspect the file and section sizes of a native executable or object
#[derive(Args)]
pub struct Size {
    pub file: PathBuf,
    /// Rank named functions by size
    #[usage(long)]
    pub by_function: bool,
    /// Group named functions by module where identifiable
    #[usage(long)]
    pub by_module: bool,
    /// Group numbered Deox instantiations by source symbol
    #[usage(long)]
    pub by_generic: bool,
}

/// List declarations, or inspect the symbol at a one-based LINE:COLUMN
#[derive(Args)]
pub struct Query {
    pub file: String,
    /// One-based line and Unicode character column in the entry file
    #[usage(long)]
    pub at: Option<String>,
    /// Complete a name or module member at the cursor
    #[usage(long)]
    pub complete: bool,
    /// Output a JSON array with zero-based UTF-16 ranges
    #[usage(long)]
    pub json: bool,
    /// Read the entry buffer from standard input
    #[usage(long)]
    pub stdin: bool,
    /// Use a local standard library tree for source navigation
    #[usage(long)]
    pub std_dir: Option<PathBuf>,
}

/// Create a Deox project without overwriting existing files
#[derive(Args)]
pub struct Init {
    pub path: Option<PathBuf>,
}

/// Build and execute a native program, forwarding arguments after --
#[derive(Args)]
pub struct Run {
    /// Source file (default src/main.dx)
    pub file: Option<String>,
    #[usage(double_dash = "required")]
    pub args: Vec<std::ffi::OsString>,
    #[usage(short = 'O', choices("0", "2", "s", "z"))]
    pub level: Option<String>,
    #[usage(long)]
    pub timings: bool,
    #[usage(long)]
    pub std_dir: Option<PathBuf>,
    #[usage(flatten)]
    pub policy: Policy,
    #[usage(flatten)]
    pub libraries: Libraries,
    #[usage(flatten)]
    pub cache: Cache,
}
