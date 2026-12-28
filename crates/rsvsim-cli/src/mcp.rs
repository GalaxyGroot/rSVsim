//! `rsvsim mcp`: the MCP server (rsvsim-mcp) on standard input and output,
//! or a bridge to the server of an open rsvsim-vision window.

use std::process::ExitCode;

use crate::output::CmdResult;

pub fn run(attach: Option<&Option<String>>) -> CmdResult {
    let (input, mut output) = (std::io::stdin(), std::io::stdout());
    match attach {
        Some(server) => rsvsim_mcp::tcp::attach(
            &rsvsim_mcp::info_dir()?,
            server.as_deref(),
            input,
            output,
        )?,
        None => rsvsim_mcp::serve(
            &mut rsvsim_mcp::Commands::new(),
            &mut input.lock(),
            &mut output,
        )
        .map_err(|e| format!("the client is gone: {e}"))?,
    }
    Ok(ExitCode::SUCCESS)
}
