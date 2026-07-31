# ACP client compatibility spike

This crate is the Phase 0 compatibility spike for `specs/codex-warp/TECH.md`.
It uses the official Rust `agent-client-protocol` SDK to connect to a local ACP
agent over stdio.

## Deterministic fixture

`acp-echo-fixture` is a deterministic JSON-RPC ACP process used by the crate's
integration tests. It supports initialization, session creation, streamed
thought/text updates, a permission round trip, session cancellation, malformed
output, controlled EOF, and a non-responsive prompt.

## Probe

Probe an ACP executable without a shell:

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

Run the command from an environment where `OPENAI_API_KEY` and `CODEX_API_KEY`
are absent. The Phase 0 SDK launch configuration can add environment variables
but cannot clear inherited variables; production launch code therefore needs a
narrow custom process-launch seam or an upstream SDK addition before it can
guarantee subscription-only authentication.

The probe auto-selects the first permission option. It is for compatibility
validation only and is not the production permission policy. The optional auth
check uses codex-acp 1.1.7's adapter-specific `authentication/status` JSON-RPC
extension and redacts the returned account email; standard ACP initialization
only advertises available auth methods and does not identify the active one.
