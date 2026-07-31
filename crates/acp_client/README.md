# ACP client

This crate contains the native ACP runtime and the Phase 0 compatibility tools
for `specs/codex-warp/TECH.md`. It uses the official Rust
`agent-client-protocol` SDK schema and dispatcher to connect to a local ACP
agent over stdio.

## Production conversation runtime

`AcpConversationSession::launch` starts one long-lived native ACP process and
session. The returned cloneable `AcpSessionHandle` supports sequential prompt
turns on the same connection. Callers that must cancel initialization can use
`AcpConversationSession::start`, retain its handle immediately, and await the
returned launch separately:

```rust,no_run
use acp_client::{AcpConversationSession, AcpLaunchConfig, AcpTurnEvent};

# async fn example() -> Result<(), Box<dyn std::error::Error>> {
let config = AcpLaunchConfig::new("codex-acp", std::env::current_dir()?);
let session = AcpConversationSession::launch(config).await?;
let events = session.prompt("Explain this project").await?;

while let Ok(event) = events.recv().await {
    match event {
        AcpTurnEvent::Finished(_) | AcpTurnEvent::Failed(_) => break,
        _ => {}
    }
}

session.shutdown().await?;
# Ok(())
# }
```

The runtime:

- resolves bare executable names only from absolute `PATH` entries and launches
  the resulting file directly without a shell
- clears the inherited environment, then restores only a reviewed baseline for
  executable lookup, home/profile and Codex state, temporary files, locale,
  TLS/proxy settings, and DBus/XDG locations; API keys and unrelated Warp
  environment values are not inherited
- initializes ACP V1, optionally requires the sanitized Codex
  `authentication/status` result to be `chat-gpt`, and creates one session;
  cancellation remains available throughout all three handshake stages
- reuses that process, connection, and session for normal follow-up prompts
- denies ACP permission requests by default
- emits SDK-independent text, reasoning, plan, tool, usage, finish, and failure
  events through bounded update delivery with a separate terminal control path
- sends `session/cancel` before bounded teardown; cancellation ends the actor
  without waiting for a full update queue to drain, and fatal/cancel terminal
  events are delivered only after process cleanup completes
- continuously drains stderr into a fixed-size buffer and retains none of its
  adapter-controlled contents
- rejects protocol frames larger than 8 MiB
- creates a separate process group and kills/reaps it during Unix teardown

`AcpTimeouts` controls initialize, authentication, session creation, prompt,
cancellation, and shutdown bounds. Prompt calls are serialized; attempting a
second prompt while one is active returns `AcpErrorKind::Busy`.

## Deterministic fixture

`acp-echo-fixture` is a deterministic JSON-RPC ACP process used by the crate's
integration tests. It supports initialization, session creation, streamed
thought/text updates, a permission round trip, session cancellation, bounded
queue saturation/overflow, malformed output, controlled EOF, and non-responsive
initialize/authentication/session-creation/prompt stages.

## Probes

Exercise the production subprocess/session path with content-free output:

```sh
cargo run -p acp_client --bin acp-runtime-probe -- \
  --command npx \
  --arg=-y \
  --arg=@agentclientprotocol/codex-acp@1.1.7 \
  --prompt "Reply briefly" \
  --follow-up-prompt "Reply briefly again"
```

This probe strips API-key variables itself and prints only event counts and stop
reasons. It does not print prompts, streamed content, session IDs, account data,
or adapter stderr.

Probe the lower-level SDK compatibility path without a shell:

```sh
cargo run -p acp_client --bin acp-probe -- \
  --command npx \
  --arg=-y \
  --arg=@agentclientprotocol/codex-acp@1.1.7 \
  --query-authentication-status \
  --prompt "Reply with exactly: warp-acp-ok" \
  --restart-load-prompt "Reply with exactly: warp-acp-loaded"
```

The restart/load option intentionally keeps the ACP session ID internal. Output
contains only negotiated capabilities, sanitized auth status, session options,
update kinds, permission option descriptors, and stop reasons. To exercise a
permission request, add `--session-mode read-only` and use a prompt that asks
Codex to run a harmless command.

Run the lower-level compatibility probe from an environment where
`OPENAI_API_KEY` and `CODEX_API_KEY` are absent. Unlike the production runtime,
the Phase 0 SDK launcher can add environment variables but cannot clear inherited
variables.

The probe auto-selects the first permission option. It is for compatibility
validation only and is not the production permission policy. The optional auth
check uses codex-acp 1.1.7's adapter-specific `authentication/status` JSON-RPC
extension and redacts the returned account email; standard ACP initialization
only advertises available auth methods and does not identify the active one.
