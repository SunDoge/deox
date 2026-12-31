use zed_extension_api::{self as zed, settings::LspSettings};

struct Deox;

impl zed::Extension for Deox {
    fn new() -> Self {
        Self
    }

    fn language_server_command(
        &mut self,
        id: &zed::LanguageServerId,
        worktree: &zed::Worktree,
    ) -> zed::Result<zed::Command> {
        let settings = LspSettings::for_worktree(id.as_ref(), worktree)?.binary;
        let command = settings
            .as_ref()
            .and_then(|s| s.path.clone())
            .or_else(|| worktree.which("deox"))
            .ok_or("Install deox on PATH or set lsp.deox.binary.path in Zed settings")?;
        let args = settings
            .as_ref()
            .and_then(|s| s.arguments.clone())
            .filter(|args| !args.is_empty())
            .unwrap_or_else(|| vec!["lsp".into()]);
        let env = settings
            .and_then(|s| s.env)
            .unwrap_or_default()
            .into_iter()
            .collect();
        Ok(zed::Command { command, args, env })
    }

    fn language_server_initialization_options(
        &mut self,
        id: &zed::LanguageServerId,
        worktree: &zed::Worktree,
    ) -> zed::Result<Option<zed::serde_json::Value>> {
        Ok(LspSettings::for_worktree(id.as_ref(), worktree)?.initialization_options)
    }
}

zed::register_extension!(Deox);
