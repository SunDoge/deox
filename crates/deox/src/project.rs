use crate::{Scratch, cli};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, ExitCode},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub fn init(args: &cli::Init) -> Result<()> {
    let root = args.path.as_deref().unwrap_or(Path::new("."));
    let manifest = root.join("deox.toml");
    let main = root.join("src/main.dx");
    for path in [&manifest, &main] {
        if path.try_exists()? {
            return Err(format!("{} already exists", path.display()).into());
        }
    }
    fs::create_dir_all(root.join("src"))?;
    let dir = root.canonicalize()?;
    let name = dir.file_name().and_then(|s| s.to_str()).unwrap_or("app");
    let file = fs::File::create_new(&manifest)?;
    let setup = || -> Result<()> {
        writeln!(
            &file,
            "[package]\nname = {}\n\n[dependencies]",
            toml::Value::String(name.into())
        )?;
        let mut src = fs::File::create_new(&main)?;
        if let Err(e) = src.write_all(b"import std::io;\n\nfn main() -> i32 {\n    io::println(\"Hello, Deox!\");\n    0\n}\n") {
            let _ = fs::remove_file(&main);
            return Err(e.into());
        }
        Ok(())
    };
    if let Err(e) = setup() {
        let _ = fs::remove_file(manifest);
        return Err(e);
    }
    Ok(())
}

pub fn execute(args: cli::Run) -> Result<ExitCode> {
    let dir = std::env::temp_dir().join(format!("deox-run-{}", std::process::id()));
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(&dir)?;
    let tmp = Scratch(dir);
    let exe = tmp.0.join(format!("app{}", std::env::consts::EXE_SUFFIX));
    let build = cli::Build {
        file: args.file.unwrap_or_else(|| "src/main.dx".into()),
        output: Some(exe.clone()),
        level: args.level,
        timings: args.timings,
        std_dir: args.std_dir,
        libraries: args.libraries,
        cache: args.cache,
        policy: args.policy,
        ..Default::default()
    };
    crate::run(cli::Command::Build(build), None)?;
    let status = Command::new(exe).args(args.args).status()?;
    #[cfg(unix)]
    if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&status) {
        return Ok(ExitCode::from((128 + signal) as u8));
    }
    Ok(ExitCode::from(status.code().unwrap_or(1) as u8))
}
