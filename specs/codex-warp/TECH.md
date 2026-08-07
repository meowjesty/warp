# Codex ACP Backend for Warp Agent Mode

## Status

- **Target:** fork-only implementation on the Jujutsu bookmark `codex-warp`
- **Base:** `nushell-first-class` (`6036cfcd`)
- **Scope:** GUI desktop app and headless TUI
- **Initial transport:** local ACP agent over stdio
- **Initial agent:** OpenAI Codex through `@agentclientprotocol/codex-acp`
- **Identity requirement:** ChatGPT/Codex subscription login only; no Warp account and no OpenAI API key
- **Contribution strategy:** optimize for this fork; do not carry upstream rollout or migration complexity that is only useful for a public Warp release

## Executive conclusion

This is feasible, with an important qualification: Codex ACP can replace Warp's hosted inference path for an ACP-compatible subset of native Agent Mode, allowing Codex usage to consume the user's ChatGPT Codex allowance with no Warp account, Warp subscription, Warp credits, or OpenAI Platform API key. It cannot reproduce every Warp-server feature.

The implementation should not launch Codex as a terminal harness or scrape terminal output. It should add a local interactive backend below `BlocklistAIController`, alongside the existing Warp-hosted backend. The ACP backend will own a long-lived adapter subprocess and ACP session, normalize protocol updates into backend-neutral events, and feed those events through Warp's existing conversation history, action, permission, GUI, and TUI models.

The maintained adapter command is:

```sh
codex-acp
```

installed globally with:

```sh
npm install -g @agentclientprotocol/codex-acp
```

A reviewed, pinned fallback may be offered with an explicit network-execution warning:

```sh
npx -y @agentclientprotocol/codex-acp@1.1.7
```

Do not use the deprecated `@zed-industries/codex-acp` package from the old prototype.

## References and evaluated versions

- Warp ACP specification PR: <https://github.com/warpdotdev/warp/pull/9380>
- Prototype overview: <https://github.com/hajekt2/warp/blob/master/docs/ACP_CLIENT_PROTOTYPE.md>
- Prototype fork: <https://github.com/hajekt2/warp>
- Prototype implementation commit: <https://github.com/hajekt2/warp/commit/46f9a3e551827d365bc3c7a28e601305e9ac7a57>
- Maintained Codex ACP adapter: <https://github.com/agentclientprotocol/codex-acp>
- Adapter package: <https://www.npmjs.com/package/@agentclientprotocol/codex-acp>
- Codex authentication: <https://developers.openai.com/codex/auth/>
- Rust ACP SDK: <https://docs.rs/agent-client-protocol/2.0.0/agent_client_protocol/>

Versions evaluated while writing this plan:

- `@agentclientprotocol/codex-acp` `1.1.7`
- `@agentclientprotocol/sdk` `^1.3.0` through the adapter
- `@openai/codex` `^0.145.0` through the adapter
- Rust `agent-client-protocol` `2.0.0`
- Existing workspace `rmcp` `1.6`

The Rust ACP SDK no longer depends on `rmcp`, so the prototype's old reason for hand-writing a complete ACP schema may no longer apply. Phase 0 must verify wire compatibility against the real Codex adapter before choosing any custom protocol code.

## Goals

1. Let a user select **Codex ACP** for a new native Warp Agent Mode conversation.
2. Start and use local Agent Mode in both GUI and TUI without creating or signing into a Warp account.
3. Use browser-authenticated Codex ChatGPT credentials and consume the user's ChatGPT/Codex subscription allowance, never OpenAI Platform API-key billing.
4. Preserve the existing native conversation UX where the protocol supplies equivalent information:
   - streamed text
   - reasoning and plans
   - tool activity
   - permissions
   - cancellation
   - follow-up turns
   - model, reasoning, sandbox, and approval choices
   - token usage
5. Keep shared conversation, history, action, permission, and event-normalization logic common to GUI and TUI.
6. Keep adapter configuration and ACP session identity local to the device.
7. Make the process boundary safe: no shell interpolation, no secret logging, accurate capability advertisement, reliable cancellation, and reliable child reaping.
8. Preserve the current hosted backend for users who separately choose to sign into Warp.

## Non-goals

1. Reimplement Warp's server or make Codex emulate every Oz feature.
2. Route ACP through `ThirdPartyHarness`, `CodexHarness`, terminal scrollback, OSC notifications, or external-conversation upload APIs.
3. Cherry-pick the prototype wholesale. It is useful as design and test input but is far behind this checkout and bypasses current controller boundaries.
4. Add HTTP, WebSocket, or remote ACP transports in V1.
5. Read or parse `~/.codex/auth.json` directly.
6. Support `OPENAI_API_KEY`, `CODEX_API_KEY`, custom OpenAI-compatible gateways, or any OpenAI Platform API-billing mode for this backend.
7. Forward every configured Warp MCP server automatically.
8. Advertise client filesystem or terminal methods until they use Warp's shared execution and permission services safely.
9. Make ACP conversations shareable through Warp's cloud APIs.
10. Silently create a Warp account, start Warp device authorization, or use Warp authentication as a fallback when Codex authentication is missing.

## Capability boundary

“All Warp AI features” is not literally available through ACP. The realistic target is the native Warp Agent UI backed by Codex for features represented by ACP.

| Capability | Warp hosted | Codex ACP MVP | Later ACP phase | Notes |
| --- | --- | --- | --- | --- |
| Streamed assistant text | Yes | Yes | — | Native GUI/TUI transcript |
| Multi-turn conversation | Yes | Yes | — | Same live ACP session; restore depends on `session/load` support |
| Reasoning/thinking | Yes | Yes | — | Normalize ACP reasoning updates |
| Structured plans | Yes | Yes | — | Map plan entries to existing plan/todo presentation where semantics match |
| Tool-call status and terminal output | Yes | Yes | — | Initially display Codex-owned execution rather than execute it through Warp |
| Permission requests | Yes | Yes | — | Must use shared approval/action infrastructure |
| Cancellation | Yes | Yes | — | ACP cancel first, process termination fallback |
| Model/reasoning/sandbox selection | Yes | Yes | — | Values are adapter-provided, not Warp model IDs |
| Token usage | Yes | Yes | — | Provider token usage; no Warp credit calculation |
| Text/resource attachments | Yes | Limited | Yes | Add after prompt-streaming path is stable |
| Image input | Yes | No | Yes | Only advertise after native attachment conversion is implemented |
| MCP servers | Yes | No by default | Yes | Explicit per-agent allowlist only |
| Web search | Yes | Display if emitted | Yes | Codex executes it; Warp renders updates |
| Code review and adapter slash commands | Different | No | Yes | Forward only commands advertised by the active adapter |
| Codex subagents | Different | Display if emitted | Yes | Preserve Codex metadata; do not pretend they are Oz agents |
| Warp action execution services | Yes | No | Selective | Later client-side filesystem/terminal bridge |
| Oz orchestration semantics | Yes | No | No | Different orchestration model |
| Warp Drive memory/context | Yes | No | Optional via explicit MCP | No implicit cloud context upload |
| Warp server conversation sharing/cloud tasks | Yes | No | No | ACP sessions remain local |
| Passive suggestions | Yes | No | Not planned | Separate server request path |
| Warp hosted computer use | Yes | No | Not planned | Not supplied by Codex ACP |
| Warp server title/summarization | Yes | No | Local alternatives | Use local/first-prompt title without hosted calls |
| Warp codebase indexing | Yes | No | Optional via explicit MCP | Do not silently expose the index |
| Warp credits/quota | Yes | Not used | — | Hide hosted quota UI for ACP conversations only |
| Warp account/login | Required for hosted use | Not required | — | Local Agent bootstrap must not wait for Warp auth or start device authorization |

## Current architecture and insertion point

The current interactive request path is:

```mermaid
flowchart TD
    Surface[GUI or TUI input] --> Controller[BlocklistAIController]
    Controller --> Send[send_request_input]
    Send --> Response[ResponseStream]
    Response --> Hosted[generate_multi_agent_output]
    Hosted --> WarpServer[Warp multi-agent API]
    Response --> ControllerEvents[Controller stream handling]
    ControllerEvents --> History[BlocklistAIHistoryModel]
    ControllerEvents --> Actions[BlocklistAIActionModel]
    History --> Gui[GUI AI block]
    History --> Tui[TUI agent block]
```

Important current anchors:

- `app/src/ai/blocklist/controller.rs::send_request_input`
- `app/src/ai/blocklist/controller/response_stream.rs::ResponseStream`
- `ResponseStream::spawn_generate`, which currently hardcodes `generate_multi_agent_output`
- `app/src/ai/agent/api/impl.rs::generate_multi_agent_output`
- `app/src/ai/blocklist/history_model.rs::BlocklistAIHistoryModel`
- `app/src/ai/blocklist/action_model.rs::BlocklistAIActionModel`
- `app/src/ai/agent/conversation.rs::AIConversation`
- `app/src/settings/onboarding.rs`, which currently disables Agent Mode when login is skipped
- `app/src/root_view.rs`, which applies account-dependent onboarding state
- `app/src/tui/mod.rs`, whose `TuiLoginModel` currently starts device authorization and gates the TUI on `LoggedIn`
- `app/src/tui_export.rs`
- `crates/warp_tui/src/session.rs`, which currently creates the first terminal session only after Warp login
- `crates/warp_tui/src/terminal_session_view.rs`
- `crates/warp_tui/src/agent_block.rs`

The new seam belongs below `BlocklistAIController`. Backend transports must not mutate `BlocklistAIHistoryModel` directly.

## Proposed architecture

```mermaid
flowchart TD
    GuiInput[GUI input] --> Selection[Conversation backend selection]
    TuiInput[TUI input] --> Selection
    Selection --> Controller[BlocklistAIController]
    Controller --> Turn[Backend-neutral AgentTurnStream]
    Turn --> HostedBackend[WarpHostedBackend]
    Turn --> AcpBackend[AcpBackend]
    HostedBackend --> WarpApi[Existing Warp multi-agent API]
    AcpBackend --> Session[AcpConversationSession actor]
    Session --> Child[codex-acp subprocess]
    WarpApi --> Normalize[AgentBackendEvent]
    Child --> Normalize
    Normalize --> Controller
    Controller --> History[BlocklistAIHistoryModel]
    Controller --> Actions[BlocklistAIActionModel and permission broker]
    Actions --> Control[Conversation-scoped backend control channel]
    Control --> Session
    History --> GuiRender[GUI native rendering]
    History --> TuiRender[TUI native rendering]
```

### 1. Backend identity and selection

Add stable, serializable identities:

```rust
pub struct AcpAgentId(String);

pub enum AgentBackendSelection {
    WarpHosted,
    Acp(AcpAgentId),
}

pub enum PersistedAgentBackendIdentity {
    WarpHosted,
    Acp {
        agent_id: AcpAgentId,
        session_id: Option<String>,
    },
}
```

Exact names may change, but these semantics should not:

- The selected backend is copied onto a conversation when that conversation is created.
- Follow-up turns always use the conversation's backend, not the current global selector.
- Changing the selector while viewing an existing conversation starts a new conversation or an explicit fork; it never mixes hosted and ACP turns in one history.
- Existing persisted conversations without a backend field default to `WarpHosted`.
- ACP conversations have no Warp server conversation token and are never treated as cloud-backed/shareable.
- The opaque ACP session ID is local metadata and must not be sent to Warp telemetry or cloud sync.

Add a surface-scoped shared selection model so GUI and TUI do not invent separate backend state machines. Both frontends may present it differently.

### 2. Logged-out local Agent bootstrap

No Warp account is a hard architectural requirement, not a late send-time quota bypass. The app must be able to initialize the local terminal and Agent Mode model graph with `AuthStateProvider` reporting no user and without waiting for `AuthManagerEvent::AuthComplete`.

Introduce an explicit availability distinction such as:

```rust
pub enum AgentBackendAvailability {
    LocalAvailable,
    RequiresWarpLogin,
    Unavailable(BackendUnavailableReason),
}
```

The exact type may differ, but availability must be backend-specific. `AISettings::is_any_ai_enabled` must not continue serving as an indirect “has Warp account” gate for local ACP.

Required behavior:

- Skipping GUI login keeps local Agent Mode enabled when a local ACP backend is configured or selectable.
- First-run onboarding offers a clear **Continue with Codex** path. **Sign in to Warp** remains optional and is needed only for hosted/cloud functionality.
- `app/src/settings/onboarding.rs` separates user intent to enable Agent Mode from hosted-backend eligibility. Existing tests that assert “skipping login must disable AI” are replaced with backend-aware tests.
- `app/src/root_view.rs` may render the terminal, Agent input, local history, and ACP configuration without an authenticated Warp user. Hosted-only controls remain disabled or offer optional Warp sign-in.
- `app/src/tui/mod.rs` no longer automatically calls `authorize_device` merely because the process lacks a Warp login. The TUI mounts its terminal session and local Agent input immediately.
- `TuiLoginPhase`/`TuiLoginModel` is refactored into optional Warp-account state rather than a root-view gate, or removed from the local startup path. `crates/warp_tui/src/session.rs::create_terminal_session_after_login` becomes account-independent.
- Cloud MCP activation, Warp conversation polling, user-info fetches, hosted model loading, quota checks, and other user-ID-dependent models are lazy or disabled while logged out. They must not prevent local singleton/model construction.
- The ACP controller path never dereferences `ServerApiProvider`, requires a Warp user ID, or waits for cloud preference reconciliation.
- Local settings, execution profiles, ACP configuration, and conversation history have a stable device-local anonymous namespace. Signing into Warp later must not silently reassign, upload, merge, or delete ACP conversations.
- The logged-out path must remain testable with Warp API access blocked and with no persisted Warp auth token.

Hosted Warp Agent remains available only after optional Warp login. Selecting it while logged out may open the existing login flow, but Codex selection must never do so.

### 3. Local ACP agent configuration

Define a local-only configuration record similar in spirit to the prototype, without copying its old protocol stack:

```rust
pub struct AcpAgentConfig {
    pub id: AcpAgentId,
    pub display_name: String,
    pub executable: PathBuf,
    pub args: Vec<OsString>,
    pub allowed_mcp_server_ids: Vec<String>,
    pub working_directory_policy: AcpWorkingDirectoryPolicy,
}
```

Configuration requirements:

- Store executable and argument vector separately; never accept one shell command string.
- Persist through a setting with `SyncToCloud::Never`.
- Do not provide arbitrary environment-value or environment-name configuration in V1.
- Explicitly remove `OPENAI_API_KEY` and `CODEX_API_KEY` from the child environment even if Warp inherited them.
- Preserve only the reviewed platform baseline needed to find the browser-authenticated Codex credential store, including `HOME`/profile and an optional `CODEX_HOME` path.
- Give the built-in Codex config a stable ID independent of its display name.
- Require explicit confirmation before first launch and again after executable/argument changes. Confirmation can be keyed by a local hash of the launch configuration.
- Prefer a globally installed `codex-acp` executable.
- If a pinned `npx` fallback is supported, show that it downloads and executes npm code and require explicit confirmation. Never use an unpinned `npx` package in a default registry entry.
- Keep all ACP settings usable by both surfaces even if GUI and TUI expose different editors.

Likely settings location: `app/src/settings/ai.rs`, with tests asserting local-only sync behavior and schema visibility for the intended surfaces.

### 4. Backend-neutral turn stream

Introduce a backend-neutral stream contract under the controller. `ResponseStream` is currently tightly coupled to Warp's multi-agent response type, server retries, credential refresh, and `ServerApiProvider`; those hosted behaviors should remain in a hosted implementation rather than become conditions scattered through ACP code.

A conceptual event vocabulary is:

```rust
pub enum AgentBackendEvent {
    TurnStarted(BackendTurnMetadata),
    TextDelta(TextDelta),
    ReasoningDelta(ReasoningDelta),
    PlanUpdated(PlanUpdate),
    ToolCallUpdated(ToolCallUpdate),
    PermissionRequested(BackendPermissionRequest),
    UsageUpdated(BackendUsage),
    TurnFinished(BackendTurnOutcome),
    Failed(BackendError),
}
```

Design rules:

- Preserve `BlocklistAIController` as the owner of request lifecycle, active-stream registration, history updates, action queuing, status transitions, cancellation reason, and surface events.
- Wrap the existing `ResponseStream` as `WarpHostedBackend` or adapt it into the new contract with minimal behavior changes.
- Translate ACP notifications and requests to `AgentBackendEvent` inside the ACP layer.
- Convert normalized events to existing `AIAgentOutputMessageType` and shared action/history updates at one controller-owned boundary.
- Do not use `warp_multi_agent_api::ResponseEvent` as the public ACP transport abstraction. It is a server protocol and would force local ACP semantics into server-only fields.
- Keep hosted retry and connectivity behavior hosted-only. ACP restart/recovery has different safety rules.
- Tag errors by backend so hosted API errors, adapter launch failures, protocol failures, and child exits have accurate user-facing messages.

### 5. ACP runtime crate

Add a small UI-independent crate, provisionally `crates/acp_client`, that owns:

- the official Rust ACP SDK dependency if Phase 0 validates it
- stdio transport
- process launch and lifecycle
- initialize/auth/session negotiation
- prompt turns and cancellation
- inbound notification/request normalization
- request correlation and permission responses
- protocol limits and timeouts
- redacted diagnostics
- deterministic test fixtures

The crate must not depend on WarpUI, `BlocklistAIHistoryModel`, GUI components, or TUI components. Application-specific conversion belongs under `app/src/ai`.

Use cfg guards for unsupported targets. ACP subprocess support is desktop-only; WASM should compile without the process runtime and report that the backend is unavailable.

### 6. Conversation-scoped ACP session actor

Create an `AcpConversationSession` actor per active ACP conversation for the first implementation. It owns:

- one approved agent configuration snapshot
- one child process and JSON-RPC connection
- initialize result and negotiated capabilities
- the opaque ACP session ID
- current prompt-turn correlation
- cancellation state
- outstanding client requests such as permissions
- bounded, redacted process diagnostics

The process and ACP session are reused across follow-up turns. This avoids paying launch/auth/initialize cost for every prompt and preserves Codex context.

An app-level registry maps `AIConversationId` to the live actor. It may add idle shutdown later, but V1 should favor correctness over aggressive process reuse. A process-per-conversation boundary also isolates crashes and avoids assuming that the adapter safely multiplexes independent sessions.

Actor lifecycle:

1. Resolve and validate the configured executable.
2. Require launch confirmation for the exact executable/argument configuration.
3. Canonicalize and validate the workspace directory.
4. Launch using `Command::new(executable).args(args)` with piped stdin/stdout/stderr.
5. Drain stderr into a bounded redacting sink; never send raw stderr to logs or telemetry.
6. Send ACP initialize with only capabilities Warp implements.
7. Verify browser-authenticated ChatGPT/Codex login through ACP when the adapter exposes auth status. Reject API-key or custom-gateway auth modes. If browser login is absent, return an actionable “run `codex login`” state.
8. Create a new ACP session or load a persisted session when supported.
9. Send prompts sequentially and stream normalized updates.
10. On cancel, send ACP cancellation, wait for a bounded grace period, then terminate and reap the child if it does not settle.
11. On EOF, malformed frames, or child exit, fail outstanding work, resolve outstanding permission requests as cancelled/denied, and reap the child.

### 7. Session persistence and restore

Extend local `AgentConversationData` in `crates/persistence/src/model.rs` with serde-defaulted backend metadata. Because this data is already serialized as an overlay, a SQLite schema migration may not be necessary; confirm that during Phase 3 rather than assuming it.

Persist:

- backend kind
- stable ACP agent ID
- opaque ACP session ID when supplied
- last negotiated model/config selections needed to reconstruct UI

Do not persist:

- auth payloads
- environment values
- MCP headers or credentials
- adapter stderr
- arbitrary initialize/session metadata

Restore behavior:

- If the adapter advertises and successfully supports loading the persisted session, restore it and continue the same conversation.
- If session loading is unsupported, mark the transcript as locally viewable but not resumable after process/app restart. Offer “start a new Codex conversation” rather than silently creating a disconnected ACP session under the old history.
- If the adapter supports load but rejects the session, show a recoverable local-session error and offer an explicit new conversation.
- Never fall back from ACP to Warp hosted inference automatically.
- Never upload ACP transcript/session data to create a Warp external conversation.

Live process crashes are also conservative: do not replay a prompt automatically after tool activity because it could duplicate side effects. A pre-tool launch/handshake failure may be manually retried.

### 8. Prompt and content conversion

The application ACP adapter converts existing `RequestInput` data into ACP prompt content.

MVP conversion:

- user query text
- current working directory/workspace root
- model/reasoning/sandbox/approval configuration
- safe embedded text context that is already part of the explicit prompt

Later conversion:

- referenced files as ACP resources or embedded context
- images after MIME/size validation
- resource links
- additional workspace directories
- adapter-advertised slash commands

Do not send hosted-only fields such as Warp server conversation tokens, Warp credit metadata, Oz task IDs, cloud memory toggles, or Warp Drive context.

### 9. Event normalization and rendering

Map ACP updates to the richest existing shared output type that preserves semantics:

- assistant text → `AIAgentText`
- reasoning → existing reasoning message representation
- plan entries → existing plan/todo representation when status semantics align
- tool calls and terminal output → existing action/tool sections or a backend-generic tool activity message
- web/MCP activity → existing web/MCP presentation when the fields are compatible
- token usage → provider usage metadata without Warp credit cost
- subagent metadata → Codex-labeled participants, not Oz orchestration identities

Do not fabricate server IDs, run IDs, Warp costs, or Oz lifecycle events merely to satisfy an existing renderer. Where existing output variants require server-specific fields, add a local/backend-neutral representation rather than filling fields with dummy values.

GUI and TUI should continue rendering from the same stored output ordering. Any new output variants need corresponding rendering or an explicit safe fallback in both frontends.

### 10. Permissions and action control channel

ACP permission requests are bidirectional JSON-RPC requests: Warp must eventually send a correlated response. They cannot be handled as fire-and-forget history events.

Add a conversation-scoped control channel from shared action/permission handling back to `AcpConversationSession`:

```mermaid
sequenceDiagram
    participant Codex as codex-acp
    participant Session as AcpConversationSession
    participant Controller as BlocklistAIController
    participant Actions as Shared action/permission model
    participant UI as GUI or TUI

    Codex->>Session: session/request_permission
    Session->>Controller: PermissionRequested with correlation
    Controller->>Actions: Queue approval-only backend action
    Actions->>UI: Render pending approval
    UI->>Actions: Allow or deny
    Actions->>Controller: Backend permission decision
    Controller->>Session: Correlated response
    Session->>Codex: ACP permission response
```

Requirements:

- Reuse shared action status, execution-profile policy, and approval UI infrastructure.
- Do not open generic native modals directly from the ACP transport.
- Represent this as an approval-only backend action: Codex owns execution in the MVP; Warp owns the user's decision and visible status.
- Keep request IDs/correlation handles local and non-serializable. Persist only safe display history, not a live response channel.
- Define behavior for “allow once,” “allow for session,” and denial only when those choices are both offered by the adapter and representable by Warp policy.
- If the request is cancelled, the actor exits, or the conversation closes, resolve it deterministically and remove the pending action.
- TUI and GUI decisions must use the same broker; only presentation differs.

The exact representation should be decided during Phase 4. If adding a local-only `AIAgentActionType` would contaminate server/proto serialization, use a backend-permission model that integrates with `BlocklistAIActionModel` status and rendering rather than forcing it into a server action enum.

### 11. Tool execution boundary

For the safe MVP, advertise no ACP client filesystem or terminal capability. Codex may execute its own tools under its own sandbox and approval settings; Warp observes and renders the resulting ACP tool updates.

This yields useful Agent Mode without introducing a second unsafe filesystem/PTY implementation.

A later phase may implement ACP client methods, but only by adapting to existing Warp services:

- terminal requests → shared terminal/PTY execution services
- file reads → existing path permission and read services
- file writes/edits → shared diff/persistence service, with review UI where policy requires it

Do not use direct `fs::write`, hidden terminal subprocesses, or a second command executor. Path validation must use canonical roots and handle-based operations that reduce symlink/TOCTOU exposure.

### 12. MCP forwarding

The Codex adapter supports MCP, but forwarding expands the trust boundary.

V1 policy:

- advertise/forward no Warp MCP servers by default
- no wildcard option enabled by default
- configure an explicit per-agent allowlist by stable server ID
- show the resolved server list before launch/session creation
- filter environment, headers, and credentials through existing secret-aware MCP configuration paths
- never log MCP command lines with secret values, headers, or environment payloads
- do not duplicate servers that Codex already obtains from its own configuration unless the user explicitly asks for it

Phase 7 can translate allowed stdio and HTTP MCP server definitions into the adapter's session configuration after verifying the exact ACP schema.

### 13. Codex subscription authentication and Warp-account independence

This fork supports exactly one Codex billing/authentication mode for ACP: browser-authenticated ChatGPT login consuming the Codex allowance associated with the user's ChatGPT plan.

OpenAI Platform API keys and custom gateways are intentionally unsupported. This avoids accidentally charging an API account when the purpose of this feature is to use an existing Codex subscription.

Implementation policy:

- Use the credentials already managed by `codex login` and the operating-system credential store.
- Never read or parse `~/.codex/auth.json` from Warp.
- If login is needed and ACP cannot initiate browser authentication safely, offer to open a visible terminal running `codex login` through Warp's normal terminal service. Do not run a hidden login subprocess.
- Launch the adapter with `OPENAI_API_KEY` and `CODEX_API_KEY` removed, regardless of Warp's parent environment.
- If ACP exposes the active auth mode, require ChatGPT login and reject API-key/custom-gateway modes before the first prompt.
- If ACP cannot report auth mode, the stripped environment plus a successful browser `codex login` is the accepted trust boundary; document this limitation and do not add another credential source.
- Do not add API-key fields, secret selectors, gateway configuration, or API-billing copy to either frontend.

Warp authentication is independent and optional:

- Codex ACP startup, prompts, local history, settings, permissions, and restore work with no Warp account or token.
- The app does not automatically start Warp device authorization on local startup.
- No ACP request path calls Warp hosted generation, quota, credits, user-info, cloud-preference, or conversation APIs.
- A user may separately sign into Warp to regain hosted/cloud features, but doing so does not change or upload existing ACP conversations.

### 14. GUI surface

Add GUI controls using existing components and themes:

- logged-out onboarding and zero-state action to **Continue with Codex** without creating a Warp account
- backend selector for new conversations: configured ACP agent such as `Codex`, plus `Warp Hosted` only when logged in or as an explicit optional sign-in action
- adapter installation/readiness state
- first-launch command confirmation
- Codex browser-authentication guidance that never asks for an API key
- adapter model/reasoning/sandbox/approval controls populated from negotiated configuration options
- a visible backend badge on ACP conversations
- disabled cloud-only actions such as Share, with an explanatory tooltip

Likely integration points:

- `app/src/terminal/input/models/` for inline input selection behavior
- `app/src/terminal/profile_model_selector.rs` for the existing profile/model control area
- `app/src/settings/ai.rs` for settings and schema
- existing Agent View/AI block rendering for normalized output and approval actions

Do not overload a Warp model ID with an ACP backend identity. Backend selection and model selection are separate dimensions; the available model selector is backend-dependent.

Follow `gui-ui-guidelines`: use existing `ActionButtonTheme` implementations unchanged, use theme tokens, and do not add Codex-specific one-off button themes.

### 15. TUI surface

The TUI already constructs and uses the production `BlocklistAIController`, `BlocklistAIHistoryModel`, and `BlocklistAIActionModel`. Keep that architecture.

The TUI must create its terminal session and local Agent input immediately when no Warp user is present; the current device-authorization placeholder must not be the default root. Warp login becomes an optional hosted/cloud action.

Add a TUI-specific presentation for the shared backend selection/configuration model:

- add a `BackendSelector` mode alongside `ModelSelector` in `TuiInputSuggestionsMode`
- add a backend menu, likely beside `crates/warp_tui/src/model_menu.rs`
- show the selected backend in the input/status area
- make the existing model menu query the selected backend's model/config options
- render ACP permission requests through existing TUI action/approval rows
- show actionable adapter launch/auth errors without dumping stderr
- export only the shared contracts required by `warp_tui` through `app/src/tui_export.rs`

TUI settings may initially be edited through the normal TUI settings file, with selection through the menu. A full interactive executable/argv editor is not required for MVP.

Follow `tui-ui-guidelines`: use `TuiUiBuilder` semantic styles, keep cell-grid rendering separate from GUI elements, terminate elements with `.finish()`, and register TUI-owned bindings through the normal TUI keybinding path.

### 16. Hosted-only UI and behavior

Audit code that assumes every conversation has a Warp server token, authenticated user, or credit usage. For ACP conversations and logged-out local startup:

- no Warp login requirement, device-authorization side effect, credit decrement, or quota banner
- no hosted automatic retry/resume policy
- no server conversation share action
- no cloud task status
- no Warp server title/summarization request
- no Warp Drive context upload
- no server-side passive suggestions attached to the ACP conversation

Use a simple local title derived from the initial prompt until a local title strategy is added.

Do not remove hosted functionality globally. Branch on the conversation's persisted backend identity.

## Security and privacy model

### Process launch

- Stdio only in V1.
- Launch with `Command::new(executable).args(args)`.
- Never use `sh -c`, `cmd /C`, PowerShell command strings, or shell interpolation.
- Resolve the executable deliberately; do not silently execute a same-named binary from the workspace.
- Require confirmation for executable/argument changes.
- Use piped stdio and `kill_on_drop` where supported, plus explicit termination/reaping.
- Bound initialize, authentication, session creation, prompt idle, cancellation, and shutdown waits.

### Environment and secrets

- Start from a reviewed, platform-specific minimal environment baseline needed by Node/Codex, locale, HOME/profile resolution, TLS, and temporary files.
- Preserve the location of browser-authenticated Codex credentials without reading credential contents.
- Always remove `OPENAI_API_KEY` and `CODEX_API_KEY`; V1 has no setting that can add them back.
- Do not log the environment, auth payloads, MCP headers, request bodies, prompt text, or adapter metadata.
- Do not place secrets in argv.
- Do not send ACP prompt/tool data to Warp telemetry or Sentry.

### Diagnostics

- Continuously drain stderr so the child cannot block.
- Do not log adapter stderr verbatim.
- Keep a bounded diagnostic sink that records only sanitized categories and exit status.
- Redact paths, environment-looking assignments, headers, bearer values, auth messages, session IDs, and request metadata.
- User-facing errors should identify the failed stage and provide a safe next action, such as “install `codex-acp`,” “run `codex login`,” or “restart the conversation.”

### Protocol handling

- Advertise only implemented client capabilities.
- Reject unsupported inbound client method calls with a protocol-correct error.
- Bound frame/message size and outstanding request count.
- Validate IDs and correlate responses strictly.
- Treat EOF, malformed JSON-RPC, duplicate IDs, and out-of-order terminal events as explicit failures.
- Never trust adapter-provided display text as a command or filesystem path.

### Workspace and filesystem

- Canonicalize the selected workspace root before session creation.
- Reject missing, non-directory, or disallowed roots.
- Make the selected Codex sandbox/approval policy visible because the external agent, not Warp, enforces its own direct tool access in MVP.
- For future Warp-provided file methods, use root-relative, handle-based operations and revalidate at operation time to mitigate symlink swaps and TOCTOU.
- Never interpret resource URIs as local paths without scheme and root validation.

### Permissions

- Route ACP requests through shared permission/action infrastructure.
- Default to denial when correlation or UI delivery fails.
- Cancellation and process death resolve all pending requests.
- Do not translate an unknown adapter permission option into a more permissive Warp choice.

### MCP

- Forward none by default.
- Explicit allowlist only.
- No wildcard forwarding by default.
- Resolve secret references at launch without serializing their values into ACP config logs or telemetry.

## Implementation phases

### Phase 0 — SDK and adapter compatibility spike

Purpose: remove protocol and dependency uncertainty before touching Agent Mode.

Work:

1. Add an isolated experimental crate or example using `agent-client-protocol = 2.0.0`.
2. Build a deterministic echo ACP fixture process that supports initialize, session creation, prompt streaming, permission requests, cancellation, malformed output modes, and controlled EOF.
3. Launch the fixture over stdio and verify framing, concurrent client requests, cancellation, and child reaping.
4. Run the same client against pinned `@agentclientprotocol/codex-acp@1.1.7`.
5. Record the adapter's actual initialize capabilities, ChatGPT login status/auth reporting, session configuration options, content/update variants, permission options, and session-load behavior.
6. Verify that the adapter works from browser `codex login` credentials with `OPENAI_API_KEY` and `CODEX_API_KEY` absent.
7. Verify whether the official Rust SDK interoperates directly despite Rust/TypeScript package version numbering differences.
8. Decide whether any tiny transport shim is required. Do not hand-write the complete schema unless the official SDK demonstrably cannot represent the adapter's wire behavior.

Exit criteria:

- successful initialize and one text prompt against the echo fixture and real adapter
- documented negotiated capability sample with secrets removed
- confirmed ChatGPT subscription-auth path and documented whether ACP can identify the active auth mode
- cancellation confirmed on the wire
- child exits are always reaped
- explicit decision to use the official SDK or a narrowly scoped fallback

#### Phase 0 result (2026-07-31)

**Status:** complete for the Linux compatibility spike. Cross-platform process-group/job-object hardening remains Phase 8 work.

The spike lives in `crates/acp_client` and pins Rust `agent-client-protocol` `2.0.0`. It contains an official-SDK client, a deterministic stdio fixture, a content-redacting command-line probe, and subprocess integration tests. The fixture covers initialize, new/load session, streamed thought/text, a concurrent permission request while `session/prompt` is outstanding, session cancellation, malformed JSON, controlled EOF, a nonresponsive child, and PID-verified timeout cleanup.

The pinned real-adapter checks ran through:

```sh
env -u OPENAI_API_KEY -u CODEX_API_KEY cargo run -p acp_client --bin acp-probe -- \
  --command npx \
  --arg=-y \
  --arg=@agentclientprotocol/codex-acp@1.1.7 \
  --query-authentication-status \
  --prompt '<redacted compatibility prompt>' \
  --restart-load-prompt '<redacted follow-up prompt>'
```

The probe output intentionally excludes ACP session IDs, prompts, streamed content, raw metadata, account email, and adapter stderr.

**Wire compatibility and capabilities**

- Rust SDK `2.0.0` negotiated ACP protocol V1 directly with `codex-acp` `1.1.7`; no framing or schema transport shim was required for initialize, new/load session, prompt, updates, permission responses, mode changes, or cancellation.
- A basic text turn succeeds with an empty/default client-capability set. No optional client capability is mandatory for the ChatGPT text MVP. Richer client implementations are still needed when Codex requests filesystem/terminal operations, permissions, elicitation, or other optional interactions.
- The adapter identified itself as `@agentclientprotocol/codex-acp` `1.1.7`, title `Codex`.
- Advertised capabilities were: session load; session list/delete/resume/close/additional-directories; image and embedded-context prompts (not audio); HTTP MCP (not SSE); and auth logout.
- The adapter source also advertises the unstable `providers` capability for custom model gateways. Rust SDK `2.0.0` does not expose a feature passthrough for its schema crate's `unstable_llm_providers` field, so the default typed `InitializeResponse` drops that optional field. The subscription-only MVP neither configures nor requires custom gateways; production should treat provider routing as unsupported until the SDK exposes it cleanly.
- The successful text probe observed `available_commands_update`, `session_info_update`, `agent_message_chunk`, and `usage_update`. The permission probe additionally observed `tool_call` and `tool_call_update`; restart/load replay observed `user_message_chunk` and prior `agent_message_chunk`. The pinned adapter source maps reasoning to `agent_thought_chunk`, plans to `plan`, and command/file/MCP/web/subagent activity to tool-call updates.

**Authentication**

- With both `OPENAI_API_KEY` and `CODEX_API_KEY` absent, the real prompt and restart/load follow-up succeeded using the existing browser `codex login` session.
- Standard `initialize` advertises both `api-key` and `chat-gpt`, but does not identify the active method.
- `codex-acp` `1.1.7` provides an adapter-specific `authentication/status` JSON-RPC extension returning `api-key`, `chat-gpt`, `gateway`, or `unauthenticated`. The real probe returned `chat-gpt`. The adapter response can include account email; the spike reduces it to the auth category before printing or retaining it.
- That method predates the current underscore-prefixed ACP extension convention and is not a portable ACP guarantee. The strongest non-file-reading check is therefore: clear API-key variables at launch, query this pinned adapter extension when available, and require `chat-gpt`; otherwise report that active auth cannot be proven from standard ACP alone.
- The official SDK subprocess config can add/override environment variables but cannot remove inherited variables. Production needs a narrow reviewed process-launch seam (or an upstream SDK API) to clear API-key/custom-gateway variables before exec. This is a launch-control gap, not a protocol-schema reason to hand-write ACP.

**Sessions and configuration**

- A new session survived adapter-process exit. A fresh `codex-acp` process successfully handled `session/load`, replayed prior user and agent history over `session/update`, and completed a follow-up prompt. Restore therefore depends on the Codex thread remaining in Codex's local session store; a missing, archived/deleted, or incompatible thread must be surfaced as non-resumable rather than reconstructed by replaying side effects.
- The adapter implementation keeps a map of sessions and has multiple-session coverage, so one process can multiplex sessions. The initial Warp runtime should still use one process per conversation for lifecycle and fault isolation; multiplexing is only a later measured optimization.
- Advertised modes were `read-only`, `agent`, and `agent-full-access` (initially `agent`).
- Advertised configuration categories were mode; collaboration mode (`default`, `plan`); model; reasoning effort; and fast mode (`off`, `on`).
- The account-specific model sample was `gpt-5.6-sol`, `gpt-5.6-terra`, `gpt-5.6-luna`, `gpt-5.5`, `gpt-5.4`, and `gpt-5.4-mini`, initially `gpt-5.6-sol`. The list is dynamic and must never be hard-coded as the global catalog.
- The observed reasoning-effort values were `low`, `medium`, `high`, `xhigh`, `max`, and `ultra`, initially `high` for the selected model. Availability is model-specific and must be rendered from each session response.

**Permissions and lifecycle**

- In `read-only` mode, a harmless temporary-file command produced a correlated `session/request_permission` while the prompt remained pending. The observed options were `allow_once` (`allow_once`), `allow_always` (`allow_always`), `accept_execpolicy_amendment` (`allow_always`), and `reject_once` (`reject_once`). Labels and optional policy/network amendments are request-specific, so Warp must render the provided descriptors rather than infer a fixed button set.
- ACP `session/cancel` was observed by the fixture and returned `cancelled`.
- Malformed output and mid-prompt EOF fail the connection instead of hanging.
- Timing out a nonresponsive fixture drops the SDK connection and reaps the direct child; the Unix test verifies process disappearance by PID. Production still needs process-group/job-object termination to cover adapter descendants on Linux, macOS, and Windows.

**Locked implementation decision:** use the official Rust SDK for typed ACP V1 schema, connection dispatch, and stdio framing. Add only a narrow production process launcher for environment removal and descendant-aware termination. Keep the Codex auth-status call as an optional, sanitized adapter extension. Do not hand-write a parallel ACP schema.

### Phase 1 — Logged-out local Agent bootstrap

Purpose: remove Warp account authentication as a prerequisite for constructing and using the local Agent Mode surface before adding Codex transport complexity.

Work:

1. Add backend-specific availability so local ACP availability is independent of Warp hosted eligibility.
2. Update `app/src/settings/onboarding.rs` and its tests so skipping account creation preserves local Agent intent.
3. Update `app/src/root_view.rs` so the GUI terminal, Agent input, local settings, and local history mount without `AuthComplete`.
4. Refactor `app/src/tui/mod.rs` so missing Warp auth does not start device authorization automatically or block mounting.
5. Update `crates/warp_tui/src/session.rs` to create the first terminal session independently of `TuiLoginPhase::LoggedIn`.
6. Make user-ID/cloud-dependent models lazy, optional, or inert in local mode.
7. Define and test stable device-local persistence ownership for conversations created without a Warp user.
8. Keep optional Warp login available only when the user selects hosted/cloud functionality.

Exit criteria:

- a clean GUI profile can skip Warp login and reach a usable terminal plus local Agent backend selector
- a clean TUI profile starts a terminal session and local Agent input without showing or opening Warp device authorization
- no Warp auth token, user ID, or reachable Warp API is required to construct the local controller/history/action model graph
- selecting hosted functionality while logged out offers optional Warp login without changing local ACP state
- signing into Warp later does not upload, re-key, or delete anonymous local conversations

#### Phase 1 result (2026-07-31)

Phase 1 is complete for native GUI and TUI builds.

**Backend availability and local intent**

- Added a shared, process-scoped `AgentBackendSelectionModel` with `WarpHosted` and `LocalAcp` selections. Native logged-out profiles default to local ACP; Warp-hosted availability requires a non-anonymous Warp account. Conversation-scoped backend identity remains Phase 3 work.
- Added a device-local `local_agent_enabled` setting with `SyncToCloud::Never`. Native Agent entrypoints, default Agent session mode, and local conversation history use selected-backend eligibility instead of inheriting hosted/account-gated eligibility.
- Codex onboarding selects `LocalAcp` and preserves local Agent intent when account creation is skipped. Generic third-party CLI-agent onboarding remains a separate path and is not mapped to ACP.

**Logged-out bootstrap and optional login**

- GUI startup mounts the workspace after first-run onboarding when local ACP is available. A logged-out empty workspace creates a terminal, keeps local history/settings available, and does not wait for cloud initial load. Logging out retains the live native workspace and terminal shell while refreshing account-dependent UI.
- TUI startup now has an idle `LoggedOut` phase, creates its terminal/controller graph before authentication, and defaults to the terminal surface. Missing Warp credentials do not initiate device authorization. Logout and failed optional login retain the local terminal.
- Hosted selection remains explicit: logged-out hosted actions request optional Warp login, while local selection never falls through to hosted login or server dispatch. Direct Agent actions and the final hosted send boundary reject disabled backends.
- ACP transport intentionally remains unavailable in this phase; selecting the enabled local backend reaches the native Agent surface but returns a local transport-not-yet-available error until Phase 2.

**Cloud inertness and persistence ownership**

- Conversation/task/model fetches, websocket lifecycle, cloud-object polling and refresh, preference reconciliation, and preference writes are inert without current Warp authentication. Delayed cloud callbacks recheck authentication before applying responses.
- Conversations created without a server token remain device-local when unrelated cloud metadata is merged. Later Warp sign-in does not assign a server token, upload, re-key, or delete those conversations.
- Durable ACP backend/session metadata and backend-scoped restore remain Phase 3 work. The existing shared-database deletion on explicit Warp logout is unchanged for account isolation; Phase 1 guarantees retention across later sign-in and retention of live local terminal sessions, not durable local conversation retention across explicit logout.

**Validation**

- Passed `cargo check -p onboarding --tests`, `cargo check -p warp --features tui --tests`, and `cargo check -p warp_tui --tests`.
- Passed crate-scoped Clippy for onboarding, Warp TUI, and Warp with TUI tests. The Warp commands required `-A deprecated` only for the two pre-existing `try_next` warnings in `app/src/ai/blocklist/orchestration_event_streamer.rs`.
- Passed the onboarding suite plus focused backend selection, settings/onboarding, root/workspace, cloud-preference, app-side TUI auth, TUI session, and TUI root tests. `cargo-nextest` was unavailable, so validation used `cargo test`.
- A real PTY launch of `warp-tui-oss` with API-key environment variables removed rendered `Starting terminal`, `Warp Agent CLI`, and `Not signed in` without showing or opening device authorization.
- Final focused code review found no blocking Phase 1 regressions. Cross-platform cloud verification was not run for this phase.

### Phase 2 — Core stdio backend and normalized streaming

Work:

1. Add the UI-independent ACP runtime crate.
2. Add `AgentBackendEvent` and a backend-neutral turn stream below `BlocklistAIController`.
3. Preserve the current hosted `ResponseStream` behavior behind `WarpHostedBackend`.
4. Implement ACP process launch, initialize, new session, prompt, update streaming, and cancellation.
5. Normalize text, reasoning, plan, tool status, usage, completion, and failure events.
6. Use the echo fixture for all automated protocol tests.
7. Add an internal/dev configuration path before adding polished selectors.

Exit criteria:

- a Codex prompt renders native streamed output through the normal history path with no Warp user ID or hosted API access
- no direct transport-to-history mutation
- follow-up prompt reuses the same live child/session
- cancelling the turn sends ACP cancellation and leaves no child process behind
- hosted controller tests remain unchanged or are ported without behavior drift

#### Phase 2 result (2026-07-31)

**Status:** complete for the native Linux implementation. Durable backend/session
identity remains Phase 3, interactive permissions remain Phase 4, and Windows job
objects plus cross-platform process hardening remain Phase 8.

**Runtime and lifecycle**

- Promoted `crates/acp_client` from a one-turn compatibility spike to a UI-independent
  conversation actor. It uses the official SDK schema and dispatcher with a Warp-owned
  stdio launcher that clears the inherited environment and restores only a reviewed
  baseline for executable lookup, home/profile and Codex state, temporary files, locale,
  TLS/proxy settings, and DBus/XDG locations. API keys and unrelated Warp environment
  values are not inherited. The launcher also drains and discards bounded stderr input,
  rejects protocol frames larger than 8 MiB, initializes ACP V1, requires the Codex
  adapter's sanitized `chat-gpt` auth status, and creates one session per live conversation.
- Normal follow-up prompts reuse the same child, JSON-RPC connection, and ACP session.
  Prompt commands and update channels are bounded, while terminal control events have
  independent capacity so cancellation and process cleanup cannot deadlock behind a full
  update queue. Queued updates are drained before the terminal event, only one turn may
  be active, and the runtime applies stage-specific initialization, auth, session,
  prompt, cancellation, and shutdown timeouts.
- A process owner and cancellation handle are registered immediately after spawn, before
  initialize, authentication, or session creation completes. Cancellation can interrupt
  each handshake stage, sends `session/cancel` for active prompts, resolves ACP permission
  requests as cancelled, terminates the actor, and kills the Unix process group when
  necessary. Cancelled and fatal terminal events reach the controller only after successful
  process cleanup; cleanup failure produces a backend failure instead of a false terminal
  result. Phase 2 intentionally denies permission requests rather than auto-approving them;
  the shared interactive permission broker is Phase 4.

**Controller and normalized history path**

- Added a backend-neutral `AgentBackendEvent` stream below `BlocklistAIController`.
  An app-singleton session manager atomically owns one live/launching actor per
  `AIConversationId` across controllers, uses opaque generations so stale streams cannot
  evict replacements, and shuts sessions down for terminal-scoped removals/clears and
  terminal-less history deletion. ACP protocol notifications are normalized in
  `acp_client`, accumulated into stable
  text/reasoning/plan/tool snapshots in the app ACP adapter, and converted to shared
  `AIAgentOutputMessage` values only at the controller-owned history boundary. The
  transport has no WarpUI or history-model dependency.
- Preserved the existing hosted `ResponseStream`, hosted credential refresh, retry,
  network recovery, shared-session forwarding, telemetry, and server-event handling.
  `PendingResponseStreams` now owns either hosted or local handles behind the same
  registration/cancellation interface without translating hosted server-only actions
  into ACP events.
- Local text and reasoning use the existing shared output renderers in both GUI and TUI.
  Until richer backend-generic tool rows are added, plan and Codex-owned tool snapshots
  use deterministic markdown messages through that same shared history path; they are
  never converted into executable Warp actions. ACP usage records context-window
  occupancy and optional provider cost without fabricating Warp credits or per-turn
  input/output token counts.
- Phase 2 initially added an internal configuration path that defaulted to an
  already-installed `codex-acp` executable with no arguments. Bare executable names were
  resolved only through absolute `PATH` entries, so `.` or another relative entry could not
  select checkout-local code. During the spike this path used `WARP_ACP_COMMAND`,
  `WARP_ACP_ARGS_JSON`, and the explicit `WARP_ENABLE_LOCAL_ACP=1` development opt-in; Phase 5
  removed those temporary environment controls in favor of the single typed device-local
  setting and exact executable/argv confirmation flow described below.

**Validation**

- Passed all 23 `acp_client` tests: the original eight compatibility cases, seven
  production session cases, and eight runtime/process unit cases. Coverage includes two
  turns on one PID/session, reviewed-environment isolation, absolute-path executable
  resolution, exact normalized event ordering, cancellation during initialize/auth/session
  creation, exact draining of a full 64-entry update queue, overflow failure only after
  child reaping, cleanup-failure precedence over protocol failures, malformed/EOF
  behavior, timeouts, frame limits, and PID-verified reaping.
- Passed `cargo check -p warp --features tui --tests`, focused local-backend/history tests,
  `cargo clippy -p acp_client --all-targets -- -D warnings`, and Warp Clippy with only the
  documented unrelated `large_enum_variant` and two deprecated `try_next` diagnostics
  allowed.
- The sanitized production-runtime probe succeeded against pinned `codex-acp` for an
  initial prompt and follow-up on the same actor with API-key variables absent; both turns
  ended normally and emitted text plus usage updates. Probe output contained only event
  counts and stop reasons.
- A live `warp-tui-oss` controller-path capture was attempted twice with the documented
  `script` fallback because `tmux` is unavailable. The nested PTY could not complete
  Warp's terminal-capability probe, so no live transcript claim is made. The shared
  history conversion is covered by focused tests, but an interactive GUI/TUI smoke test
  remains recommended when a suitable terminal driver is available.

### Phase 3 — Backend selection and local conversation persistence

Work:

1. Add stable `AcpAgentId`, local agent configuration, and shared backend selection model.
2. Persist backend identity and ACP session ID in local conversation data.
3. Default old conversations to hosted.
4. Prevent backend switching within an existing conversation.
5. Implement adapter session load if Phase 0 confirms support.
6. Mark ACP conversations non-cloud and suppress server-token assumptions.
7. Add local title behavior.

Exit criteria:

- new conversations retain their chosen backend; logged-out new conversations default to the configured local Codex backend
- hosted and ACP conversations coexist in one history safely when the user later opts into Warp login
- restart restores the transcript and either resumes the ACP session or clearly marks it non-resumable
- ACP metadata is never synced to Warp cloud settings or conversation APIs

#### Phase 3 result (2026-07-31)

**Status:** complete for backend identity, device-local persistence, and Codex session restore. ACP context import/forking and rewind remain intentionally unavailable; interactive permission handling remains Phase 4.

**Stable backend identity and selection**

- Added the stable device-local Codex agent ID `codex` and an `AcpAgentConfig` describing its executable, argument list, allowed MCP servers, and active-terminal working-directory policy. `AgentBackend::Acp(AcpAgentId)` replaces the temporary undifferentiated local variant.
- The backend selector is consulted only when creating a conversation. Each `AIConversation` captures a `PersistedAgentBackendIdentity`; all later dispatch uses that conversation-scoped identity, so changing the global selector cannot switch an existing conversation or silently fall back to hosted execution.
- Logged-out native profiles default new conversations to the configured Codex backend when local processes are supported. Legacy persisted rows omit backend identity and deserialize as `WarpHosted`, preserving existing behavior.

**Session persistence and restore**

- `AgentConversationData` now persists ACP agent identity plus an optional opaque session ID. Hosted identity is the serde default and is omitted from newly serialized hosted rows. Session IDs are never logged or used as cloud identifiers.
- The controller records the session ID only after ACP startup succeeds. Restored conversations use production `session/load`; unsupported load capability and rejected/missing provider sessions produce distinct non-resumable errors and never fall back to a new session. A conversation with no established ID may retry initial `session/new` after startup failure.
- Session termination is shared per registry entry, so response cancellation and conversation clear/delete join the same process cleanup instead of racing duplicate termination requests. Cancellation terminal events are emitted only after cleanup, including cancellation before registry insertion.

**Device-local transcript, outcome, and title persistence**

- ACP optimistic exchanges are synthesized into local `api::Task` rows without a database migration. The representation preserves user queries, working directory, assistant text, reasoning, timestamps, globally unique message IDs, and success/cancelled/failed outcomes. Interrupted streaming restores as cancelled rather than falsely successful.
- Restored transcripts use Warp's local persisted history while the adapter's load-time replay notifications are ignored. Local optimistic roots retain user-renamed descriptions, and local rename actions update/persist the title without calling the Warp server API.
- Historical metadata carries backend identity before a conversation is loaded, so local/cloud coexistence and capability decisions do not depend on materializing the full transcript.

**Cloud isolation and unsupported context operations**

- ACP restore ignores stale server tokens and hosted fork metadata. ACP conversations reject server-token and server-metadata assignment, are excluded from server-token reverse indexing, report no cloud metadata, and are not re-keyed when unrelated cloud metadata is merged after Warp sign-in.
- Fork and rewind are unavailable because copying or truncating Warp's transcript cannot preserve or remove Codex provider context safely. The history model rejects ACP forks before persistence; rewind exits before cancellation, diff reversion, or transcript truncation. Agent management, conversation details, command palette, block/footer/header controls, slash commands, Agent View entries, and context menus suppress the unsupported affordances for both loaded and historical ACP conversations.

**Validation**

- Passed all 27 `acp_client` tests (8 unit, 8 compatibility, and 11 conversation-session tests), including fresh-process load, rejected/unsupported load, opaque session publication, cancellation, and child reaping.
- Passed all 24 persistence tests, including legacy hosted defaults, ACP identity/session round trips, and hosted-identity omission.
- Passed Warp test-target compilation plus focused backend, local ACP, task outcome/title, conversation restore, history/persistence, conversation details, and fork-capability suites with Cargo limited to three build jobs and three test threads. The history-model suite passed 77/77 and the conversation suite passed 37/37.
- The broader Agent Conversations module passed 57/60; its three unrelated async-fetch tests fail because their fixture does not register the pre-existing `AppExecutionMode` singleton. The ACP historical fork-capability test in that module passed.
- Passed `./script/format`, strict `acp_client` and persistence Clippy, and Warp lib/test Clippy with only the documented unrelated deprecated `try_next` and `large_enum_variant` allowances.
- Cross-platform cloud verification was not launched because Phase 3 is still uncommitted and therefore cannot be checked out by remote runners; no commit or push was created implicitly for verification.
- Final independent review found no remaining Phase 3 correctness blockers.

### Phase 4 — Shared permissions and tool activity

Work:

1. Add the conversation-scoped backend control channel.
2. Bridge `session/request_permission` into shared action/permission state.
3. Render pending/allowed/denied/cancelled tool activity in GUI and TUI from the same model state.
4. Return exactly one correlated ACP response for each request.
5. Handle process death, cancellation, view closure, and stale decisions.
6. Keep tool execution owned by Codex in this phase; advertise no Warp client fs/terminal capabilities.

Exit criteria:

- a Codex command/file permission request is visible and actionable in both surfaces
- allow and deny responses reach the correct ACP request
- unknown/stale/cancelled requests fail closed
- tool event ordering remains stable in restored transcript data

#### Phase 4 result (2026-07-31)

**Status:** complete for shared ACP permission control and inline tool activity in the GUI and TUI. Codex remains the sole tool executor; Warp advertises no client filesystem or terminal capabilities and only returns the exact adapter-provided permission decision.

**Runtime and ordering**

- `acp_client` normalizes `session/request_permission` into opaque process-local request IDs, exact adapter option IDs/names/kinds, and the associated tool update. Raw SDK responders and JSON-RPC IDs never leave the crate.
- Permission callbacks use a separate bounded channel from ordinary turn updates so a saturated update queue cannot deadlock the adapter while it waits for a decision. Both channels carry per-turn sequence numbers assigned under the shared session lock and are merged back into callback order before reaching the app, preserving prior reasoning/text/tool transcript order.
- A valid decision atomically removes the pending responder, validates that the selected raw option ID was advertised, and sends exactly one ACP response. Duplicate, unknown, stale, unsupported, closed, and overflowed requests fail closed. Invalid unadvertised selections do not consume the request, so it can still be explicitly cancelled.
- Actor shutdown, turn cleanup, cancellation, process death, and queue overflow drain pending responders as cancelled. Normal completion establishes a shared-lock terminal barrier, closes both event channels, and rejects late callbacks before publishing `Finished`. Overflow is latched so a later permission cannot be surfaced after an earlier update has already been dropped.

**Shared broker and lifecycle**

- `AcpSessionManager` owns a non-serializable permission sidecar bound to conversation ID, ACP session generation, opaque runtime request ID, and the stable local tool message ID. No live control handle, ACP request/session ID, raw option ID, or decision state is written to conversation persistence.
- The broker exposes safe pending/allowed/denied/cancelled snapshots to both frontends while retaining raw adapter option IDs only in the live control entry. Allowed and denied snapshots retain the exact adapter label selected by the user.
- First valid decision wins. Session-generation checks reject stale clicks against a replacement adapter process. Unknown future option kinds remain visible but disabled, and duplicate concurrent requests for the same tool are cancelled rather than replacing and stranding the first actionable request.
- Pending requests are cancelled on turn failure/cancellation and conversation close/delete/clear. Closed conversations release their in-memory permission sidecars. Restored conversations contain stable tool transcript rows but intentionally have no actionable permission state.

**GUI and TUI behavior**

- Both surfaces attach the permission card directly after the matching stable `local-acp:tool:<tool_call_id>` transcript row and invoke the same broker methods. Tool execution is never synthesized as a hosted `AIAgentActionType`, preventing Warp from executing a Codex-owned tool a second time.
- The GUI uses retained existing `ActionButton` views and existing `SecondaryTheme`/`NakedTheme` styles. A pending ACP request participates in the existing blocked-input/focus predicate; resolution redraws the card without emitting another blocked-attention notification.
- The TUI uses a retained `TuiOptionSelector`, exact adapter option order and labels, disabled unknown options, `Enter` to select, and `Esc` to cancel. The oldest pending broker request deterministically replaces the normal composer until resolved.
- Both surfaces render pending, allowed, denied, and cancelled states. Permission state is deliberately process-local and is not reconstructed as actionable after restart.

**Validation**

- All 31 `acp_client` tests passed (9 unit, 8 compatibility, and 14 conversation-session tests). Deterministic wire coverage includes exact allow/reject/cancel responses, duplicate-response rejection, unadvertised-option rejection, reasoning-before-permission ordering, terminal-barrier cleanup, lifecycle cancellation, queue overflow, and child reaping.
- All 12 focused Warp local-ACP backend tests passed. TUI coverage passed 2 permission-card tests (including full render-to-lines output), 49 Agent block tests, and 11 terminal-session state tests.
- `./script/format` passed. Strict scoped Clippy passed for `acp_client`, `warp_tui`, and the Warp lib/tests with three build jobs; the broad frontend invocations allow only the pre-existing `deprecated` and `clippy::large-enum-variant` findings.
- No live GUI or TUI visual verification was completed in this environment: `tmux` and `expect` were unavailable, and the available `script` fallback exited on stdin EOF before capturing a frame. Compile, unit, render-to-lines, formatting, and Clippy validation are used instead; this limitation should be closed during the dedicated GUI/TUI verification phases.

### Phase 5 — GUI configuration and selector

Work:

1. Add local ACP settings and built-in Codex adapter definition.
2. Add installation/readiness/auth guidance.
3. Add backend selector for new conversations.
4. Add backend-aware model/reasoning/sandbox/approval selector.
5. Add ACP badge and disable hosted-only actions.
6. Add first-launch confirmation using existing modal/button components and themes.

Exit criteria:

- a logged-out GUI user can install/configure, confirm, select, browser-authenticate, and start Codex without creating a Warp account or editing source
- GUI startup does not open Warp login unless the user explicitly selects a hosted/cloud action
- existing hosted UX is unchanged after optional Warp login and `Warp Hosted` selection
- no custom one-off button theme is introduced

#### Phase 5 result (2026-07-31)

**Status:** implementation complete for the native GUI path. The deterministic runtime,
settings, and controller tests pass. Live pixel-level GUI verification remains pending because
this environment does not provide a display and the evaluated `codex-acp` executable is not
installed on `PATH`.

**Device-local configuration and launch approval**

- Added a schema-visible, device-local `agents.acp.codex` setting containing an executable path
  and ordered argument vector. The built-in Codex definition consumes that setting without
  modeling Codex as a Warp `LLMId`. The previous `WARP_ENABLE_LOCAL_ACP`, `WARP_ACP_COMMAND`,
  and `WARP_ACP_ARGS_JSON` production path was removed so there is one launch source of truth.
- Added a versioned SHA-256 launch fingerprint over the ACP agent ID, executable bytes, and each
  length-delimited argument in order. A private, never-synced setting stores the confirmed
  fingerprint. The controller constructs an unforgeable approved launch wrapper and validates
  the exact fingerprint before mutating conversation history or launching a process, so the GUI
  modal is not the only enforcement boundary.
- Added a workspace-owned confirmation modal using existing `PrimaryTheme` and `NakedTheme`
  buttons. It displays the executable separately from every argv entry, disables launch when the
  shared ACP readiness resolver cannot find an executable, persists approval only after the
  setting save succeeds, and is shown again after any launch tuple change. No shell command is
  assembled or executed by the modal.
- Added a non-launching `acp_client::executable_readiness` API and routed the real process launcher
  through the same resolver. Explicit paths and secure absolute `PATH` entries share one policy;
  relative `PATH` entries and non-executable files are rejected.

**GUI selection, negotiated options, and account independence**

- Added a retained Agent backend selector built from the existing Agent input button theme and
  generic menu component. It displays the active conversation's immutable backend when present,
  otherwise the next-conversation selection. Choosing a different backend always creates a fresh
  conversation. Choosing Warp Agent while logged out explicitly opens the existing Warp login
  flow; choosing Codex never does.
- Added an AI settings section showing the configured executable, every argv entry, resolved
  readiness, exact-fingerprint confirmation, the install command
  `npm install -g @agentclientprotocol/codex-acp`, and visible browser-auth guidance via
  `codex login`. Warp does not read Codex credential files or start a hidden login process.
- Promoted ACP session configuration options into normalized runtime snapshots and actor-owned
  `set_session_config_option` requests with exact ID, type, and value validation. The GUI hides
  hosted profile/`LLMId` controls for ACP conversations and shows adapter-advertised `Model` and
  `ThoughtLevel` choices after session negotiation. Unknown/custom options remain preserved in
  the runtime snapshot. Sandbox and approval controls are intentionally hidden rather than
  guessed from labels because the evaluated adapter's stable identifiers were not available in
  this environment.

**Identity and hosted-only behavior**

- Added a neutral theme-token `ACP` badge to active ACP pane headers and a local ACP backend field
  to conversation details. ACP details no longer report Warp credits as zero or default the
  execution harness to Oz.
- Hosted profile/model and inline model selectors are unavailable for ACP conversations. Share,
  remote-control sharing, local-to-cloud handoff, and fork/continue paths are gated by persisted
  backend identity at both presentation and model/action boundaries. Existing hosted behavior is
  unchanged when `Warp Agent` is selected.

**Validation**

- All 37 `acp_client` tests pass, including readiness resolution, configuration snapshot/update
  ordering, exact select/boolean setting, invalid-ID/value rejection, permissions, cancellation,
  session reload, environment stripping, and child reaping.
- Five focused backend identity/fingerprint tests, ten Warp local-ACP adapter tests, and all 35 AI
  settings tests pass with Cargo limited to three build jobs and three test threads.
- The native Warp test binary compiles with the Phase 5 GUI components. Only the pre-existing
  deprecated `try_next` warnings were emitted. Live adapter and GUI visual checks are deferred
  until `codex-acp` and a display are available.

### Phase 6 — TUI configuration, selector, and verification

Work:

1. Export the minimal shared backend contracts through `app/src/tui_export.rs`.
2. Add `BackendSelector` mode and a TUI backend menu.
3. Integrate backend-aware model/config choices.
4. Render backend status, safe errors, permissions, reasoning, plans, and tool activity with semantic styles.
5. Add render-to-lines tests.
6. Verify the real process path with `./script/run-tui`.

Exit criteria:

- a TUI user with no Warp account can start directly in a terminal, select Codex, prompt, approve/deny a request, follow up, and cancel
- TUI startup does not display or open Warp device authorization unless the user explicitly selects hosted/cloud functionality
- render-to-lines tests cover selection, streaming, permission, failure, and completion states
- real TUI rendering remains usable on light and dark themes

#### Phase 6 result (2026-07-31)

**Status:** implementation complete. The deterministic TUI and ACP suites cover the Phase 6
interaction states. A real OSS TUI binary rendered the logged-out Codex launch-confirmation frame
in a PTY; the full `./script/run-tui` wrapper remained in its additional resource/schema build when
the bounded verification window expired, so a complete live Codex permission round trip remains a
manual follow-up rather than a claimed automated result.

**Backend selection and account boundary**

- Exported only the shared backend identity, availability, ACP configuration, permission, and
  executable-readiness contracts through `app/src/tui_export.rs`; `warp_tui` does not depend on the
  ACP transport crate directly.
- Added a retained `BackendSelector` inline menu with `Codex (local ACP)` and `Warp Agent` rows.
  The active conversation's immutable backend wins over the next-conversation selection, changing
  backend starts a new conversation, unsupported local launch is disabled, and the input draft is
  preserved while the menu opens or closes.
- Selecting hosted Agent while logged out explicitly begins the existing TUI Warp device-login
  flow and defers conversation replacement until login succeeds. Selecting or starting Codex never
  begins Warp login. Login failure or cancellation retains the current conversation and reports a
  transient TUI error.

**Launch confirmation and configuration**

- Added a TUI-native launch confirmation that displays the exact executable, every ordered argument,
  resolved readiness, `npm install -g @agentclientprotocol/codex-acp` guidance when missing, and
  explicit `codex login` guidance. Only a ready executable exposes the `Launch Codex` action.
  Confirmation persists the exact device-local fingerprint; changed settings invalidate it and the
  controller remains the authoritative launch boundary. Prompt text is not cleared until approval
  and successful dispatch.
- Made `/model` and the footer model control backend-aware. Hosted conversations retain the existing
  `LLMPreferences` behavior. ACP conversations expose only negotiated `Model` and `ThoughtLevel`
  select/boolean options and send exact advertised IDs and values through `AcpSessionManager`.
  Unknown and safety-related categories/kinds remain preserved but are not guessed into controls;
  before negotiation the menu states that Codex settings become available after the first prompt.

**Semantic TUI presentation**

- Added a mandatory, retained, clickable `Codex`/`Warp Agent` footer segment and an Agent-backend row
  to `/status` without changing the persisted statusline schema. ACP conversations show a negotiated
  ACP model label only when one exists instead of displaying an unrelated hosted `LLMId`.
- Reused the shared normalized history renderer for ACP text, reasoning, deterministic plan/tool
  markdown, completion, cancellation, and safe failures. ACP permission cards use the shared option
  selector and theme-derived semantic styles for pending, allowed, denied, cancelled, unsupported,
  success, attention, muted, and error states; no ANSI colors are hard-coded.

**Validation**

- All focused backend-menu, backend-footer, backend-aware model, launch-confirmation, permission,
  streaming reasoning, completion, and failure render tests pass with three build jobs and three test
  threads. The full `warp_tui` suite reaches 916/920 under three test threads; the four remaining
  `/handoff` tests depend on process-global feature-flag overrides and pass individually, indicating
  existing parallel test isolation rather than a Phase 6 behavior failure.
- All 37 `acp_client` tests pass. `warp_tui` passes Clippy with `-D warnings --no-deps`; dependency
  linting is blocked by the pre-existing `large_enum_variant` warning in
  `crates/cloud_object_models/src/server_cloud_object.rs`. `./script/format` and editor diagnostics
  pass.
- The built `warp-tui-oss` binary rendered `Confirm Codex launch` with the exact `codex-acp`
  executable in a real PTY without displaying or opening Warp device authorization. `tmux` was not
  installed, and the bounded `./script/run-tui` attempt timed out during its separate bundled-resource
  settings-schema build before a second frame could be captured.

### Phase 7 — Advanced ACP capabilities

Add independently, with capability checks and tests:

- text/resource attachments
- images
- additional workspace directories
- explicit MCP allowlist forwarding
- adapter slash commands
- code review
- web-search detail rendering
- Codex subagent metadata/rendering
- model/config refresh
- optional safe Warp-provided filesystem/terminal methods backed by shared services

Each feature must update initialize capability advertisement only after it is implemented.

#### Phase 7 result (2026-08-01)

The pinned ACP V1 SDK and Codex adapter support a useful advanced subset, but not every item has a
safe end-to-end Warp mapping. Phase 7 therefore keeps each capability independent and fails closed
instead of dropping user-selected context or widening the adapter's authority implicitly.

**Implemented and capability-gated**

- `acp_client` now carries ordered, SDK-independent text, image, embedded-text-resource, and
  resource-link prompt blocks. Text and resource links use baseline ACP support; image and embedded
  resources are rejected before `session/prompt` unless the adapter advertised the corresponding
  prompt capability. Prompt and raw metadata debug output is redacted.
- The app sends the exact user query as the first block, then ordered selected text, validated image
  context, text file/rule context, and deterministically ordered explicit text/document/diff/file
  attachments. Images have MIME/signature, count, decoded-size, and aggregate prompt bounds. Drive
  objects, binary files, blocks, multi-file diffs, paths outside the canonical working directory,
  and unsupported explicit attachment forms fail before launch rather than being silently omitted.
- The runtime canonicalizes, deduplicates, and capability-checks additional workspace directories
  and sends the complete ordered list on both `session/new` and `session/load`. Warp currently sends
  an empty list because indexed codebases, project rules, and other open terminal directories do not
  constitute explicit consent to widen an external agent's filesystem scope.
- Session setup accepts neutral stdio, HTTP, and SSE MCP definitions. Stdio is baseline; HTTP and SSE
  require the adapter's advertised transport capability. Warp's device-local Codex setting contains
  an explicit installation-ID allowlist, included in the launch-confirmation fingerprint. App-level
  resolution performs exact UUID lookup and currently forwards only installed templatable stdio
  servers with fully resolved values, no custom working directory, and a securely resolved absolute
  executable. Environment values remain redacted from diagnostics.
- Available commands are retained as bounded session state, including updates published before a
  load response or outside a turn. Shared GUI/TUI completion displays only commands advertised for
  the exact active ACP conversation, preserves owned descriptions and hints, shadows colliding Warp
  commands, revalidates stale rows, and sends the exact adapter command text through the ordinary
  local query path. This covers Codex review commands (`/review`, `/review-branch`, and
  `/review-commit`) without inventing a separate review request.
- Config-option updates replace the session snapshot during and between turns, so model and other
  adapter configuration refreshes remain visible to both front-ends.
- Tool calls retain redaction-safe `rawInput`, `rawOutput`, and `_meta` values. Known Codex web-search
  queries and subagent lifecycle activity render as sanitized deterministic details; thread IDs,
  subagent paths, arbitrary raw JSON, and Oz-agent semantics are never exposed. Review/guardian
  content continues through standard ACP tool content rather than being reinterpreted as a Warp
  action.

**Intentionally unavailable or blocked**

- Warp does not advertise ACP filesystem or terminal client methods. No request handlers were added;
  optional Warp-backed methods remain deferred until they can use shared authorization, path, and
  terminal services safely.
- Automatic additional-directory derivation is deferred until Warp has an explicit selection,
  authorization, persistence, and resumed-session scope policy.
- File-based MCP installations do not yet have a durable non-secret identity. Remote Warp MCP
  definitions also do not distinguish streamable HTTP from legacy SSE before runtime probing, ACP
  cannot represent a custom stdio working directory, and local ACP sessions have no safe source for
  Warp-managed secret or OAuth values. These allowlisted cases fail closed; Warp never forwards all
  active MCP servers.
- The adapter's optional unstable `providers` capability is still omitted by the default Rust schema
  feature surface. Provider/model routing beyond standard session config options remains SDK-blocked.
- Audio prompt blocks and unstable ACP-over-ACP MCP transport are out of scope for the pinned stable
  capability surface.

**Deterministic verification**

- `acp_client` fixture coverage exercises typed prompt ordering, image and embedded-resource
  rejection, capability snapshots, explicit empty client filesystem/terminal advertisement,
  additional directories on new/load, stdio and HTTP MCP gates, command publication before/during
  turns and before load responses, config refresh, and redacted raw tool metadata.
- App and TUI focused coverage exercises deterministic attachment ordering, Drive/image rejection,
  dynamic command parsing/collision/stale selection, owned command hints, and sanitized structured
  tool rendering.

### Phase 8 — Account-independence audit, hardening, and cross-platform verification

Work:

1. Audit subscription, credits, quota, auth, sharing, title, cloud, onboarding, and local-persistence assumptions by backend.
2. Verify from a clean profile that GUI and TUI never require or automatically initiate Warp login for Codex use.
3. Run ACP integration tests with Warp API access blocked and no Warp auth token present.
4. Ensure ACP turns never call hosted generation, user-info, cloud-preference, conversation, quota, or credit APIs.
5. Ensure the adapter child never inherits `OPENAI_API_KEY` or `CODEX_API_KEY`, including when those variables exist in Warp's parent environment.
6. Add backend-safe telemetry containing no prompts, tool arguments, paths, session IDs, provider secrets, or synthetic Warp user identity.
7. Add crash recovery, timeout, redaction, path, and process-tree tests.
8. Verify Linux, macOS, and Windows because executable resolution, Node launch, process groups, path encoding, credential-store access, and child termination differ.

Exit criteria:

- a fresh user can install Warp, choose Codex, complete `codex login`, and use GUI/TUI Agent Mode without creating or signing into a Warp account
- ACP use requires no Warp token, subscription, credits, or reachable Warp API
- only ChatGPT/Codex subscription auth is accepted; OpenAI API-key billing is not exposed or inherited
- optional hosted behavior and telemetry remain correct after a separate Warp login
- process/security tests pass on all supported desktop operating systems
- no orphan adapter/Codex processes after normal completion, cancellation, crash, or app shutdown

#### Phase 8 result (2026-08-01)

**Status:** Linux implementation and deterministic verification are complete. macOS and Windows
process/security verification is intentionally deferred from the current scope; those platforms
remain required before treating the original cross-platform exit criterion as complete.

**Account and service-boundary audit**

- Local ACP dispatch returns from `BlocklistAIController::send_request_input` before hosted
  conversation data, request parameters, credential refresh, `ResponseStream`, retry, quota, or
  credit handling is constructed. The local path imports no server API provider and creates only a
  local ACP stream, local history updates, a device snapshot save, and the telemetry described
  below. Hosted dispatch and its optional Warp login flow are unchanged.
- The logged-out GUI/TUI bootstrap and selection guarantees from Phases 1, 5, and 6 remain the
  boundary: native logged-out profiles default to Codex, selecting Codex never starts Warp login,
  and selecting hosted functionality is the explicit operation that may offer Warp login. ACP
  conversation/session metadata remains device-local and guarded from server-token assignment,
  cloud merge, sharing, fork, handoff, hosted title, and credit assumptions by persisted backend
  identity.
- `acp_client` has no Warp server/client, GraphQL, HTTP, user-info, preference, conversation,
  quota, or credit dependency. Its deterministic fixture suite therefore exercises initialize,
  auth, session, prompt, cancellation, and shutdown with no Warp token or reachable Warp API. The
  subprocess environment test now starts from a parent containing `WARP_API_KEY`,
  `WARP_ACCESS_TOKEN`, `OPENAI_API_KEY`, and `CODEX_API_KEY` and proves that none reaches the
  adapter.
- The adapter environment starts from `env_clear` and adds only reviewed process, locale,
  certificate, proxy, desktop-session, temporary-directory, and Codex-home variables. Relative
  `PATH` entries are removed. Codex authentication accepts only the adapter's sanitized
  `chat-gpt` status; `api-key`, `gateway`, unauthenticated, malformed, and unknown states fail
  closed. Warp never reads or transmits the cached Codex credential.

**Privacy-safe telemetry**

- Added separate `AgentMode.LocalAcp.TurnStarted` and `AgentMode.LocalAcp.TurnCompleted` events.
  Their complete payload is limited to a resume boolean and a fixed outcome enum. They contain no
  prompt or response content, tool arguments, paths, ACP session/message/tool IDs, model/provider
  identifiers, credentials, cost, Warp user ID, or synthetic identity, and are explicitly marked
  as containing no user-generated content.
- Failure text remains user-visible locally but is reduced to the fixed `error` telemetry outcome.
  Adapter stderr is continuously drained into a fixed-size buffer and discarded, so
  adapter-controlled stderr cannot enter errors, logs, breadcrumbs, telemetry, or callers.

**Linux lifecycle hardening and validation**

- The adapter launches in its own process group. Normal shutdown, cancellation, protocol failure,
  timeout, dropped final session handles (including app/model teardown), and transport drop all
  converge on bounded group termination and child reaping. A Linux fixture now deliberately
  detaches a descendant with null stdio; tests prove both the adapter and descendant are reaped on
  explicit shutdown and final-handle drop.
- Production actor tests cover malformed frames, clean EOF crashes, prompt timeout, initialization/
  authentication/session cancellation, active-turn cancellation, full and overflowing queues,
  cleanup-error precedence, and adapter-controlled stderr redaction. Crash/failure paths remove the
  failed session actor so the next turn can start a fresh process or reload its persisted session.
- Passed all 53 `acp_client` tests on Linux with three build jobs and three test threads. The full
  Warp test graph compiles with `cargo check -j 3 -p warp --features tui --tests`; the only warnings
  are the two pre-existing deprecated `try_next` calls in the orchestration event streamer.
- A new clean-install GUI/TUI browser-login walkthrough was not repeated in Phase 8. The earlier
  logged-out startup, selector, PTY, backend-availability, local-persistence, and adapter-auth
  evidence remains applicable because this phase changes only local lifecycle telemetry and
  process hardening. A full interactive clean-profile smoke test and macOS/Windows process matrix
  remain release follow-ups.

## MVP boundary

The first usable release should include Phases 0–6 with this deliberately constrained capability set:

- one local Codex ACP adapter configuration
- stdio only
- browser-authenticated ChatGPT/Codex cached login only; OpenAI API keys are stripped and unsupported
- text prompt streaming
- reasoning and plans
- tool activity/terminal output rendering
- ACP permission requests
- cancellation
- follow-up turns in a long-lived session
- local conversation/backend/session persistence
- model, reasoning, sandbox, and approval options
- provider token usage
- GUI and TUI logged-out startup plus selection/status UI

The MVP should advertise no client filesystem or terminal capability and forward no MCP servers. Codex executes tools under its own sandbox; Warp renders activity and brokers permission decisions.

## Likely file touchpoints

The exact split should follow Phase 0 results, but the expected areas are:

### Workspace and protocol runtime

- `Cargo.toml`
- `Cargo.lock`
- proposed `crates/acp_client/Cargo.toml`
- proposed `crates/acp_client/src/`
- deterministic ACP fixture binary/tests under that crate

### Shared app/controller integration

- `app/src/ai/blocklist/controller.rs`
- `app/src/ai/blocklist/controller/response_stream.rs`
- `app/src/ai/blocklist/controller/response_stream_tests.rs`
- proposed `app/src/ai/agent_backend/` or `app/src/ai/acp/`
- `app/src/ai/agent/conversation.rs`
- `app/src/ai/blocklist/history_model.rs`
- `app/src/ai/blocklist/action_model.rs`
- `app/src/ai/blocklist/action_model/execute/` only if the shared permission representation requires it
- `app/src/settings/ai.rs`
- `app/src/settings/onboarding.rs`
- `app/src/settings/onboarding_tests.rs`
- `app/src/tui/mod.rs`
- `app/src/tui/mod_tests.rs`
- `crates/persistence/src/model.rs`

### GUI

- `app/src/root_view.rs`
- `app/src/terminal/input/models/`
- `app/src/terminal/profile_model_selector.rs`
- existing Agent View/AI block action rendering
- `crates/integration/src/test/agent_mode.rs`

### TUI

- `app/src/tui_export.rs`
- `crates/warp_tui/src/session.rs`
- `crates/warp_tui/src/ui.rs`
- `crates/warp_tui/src/terminal_session_view.rs`
- `crates/warp_tui/src/input_suggestions_mode.rs`
- `crates/warp_tui/src/model_menu.rs`
- proposed `crates/warp_tui/src/backend_menu.rs`
- `crates/warp_tui/src/agent_block.rs`
- corresponding `${filename}_tests.rs` files

### Explicitly not the integration seam

- `app/src/ai/agent_sdk/driver/harness/codex.rs`
- `app/src/ai/agent_sdk/driver/harness/codex_transcript.rs`
- `specs/codex-warp-plugin/TECH.md` and its OSC plugin path

Those features launch or observe an ambient Codex CLI session. They are not native interactive ACP backends.

## Testing strategy

### Protocol/runtime unit tests

Use the deterministic fixture to cover:

- initialize success and capability negotiation
- unsupported protocol/capability failure
- session creation
- session loading when available
- multi-turn reuse
- text/reasoning/plan/tool update ordering
- concurrent server-to-client permission request correlation
- allow, deny, stale response, and cancellation
- malformed JSON-RPC
- oversized messages
- duplicate and unknown IDs
- EOF before initialize, during a turn, and after completion
- adapter stderr backpressure
- initialize/prompt/cancel/shutdown timeouts
- child termination and reaping
- paths and argv containing spaces and non-UTF-8 data where supported
- redaction of environment-looking values, bearer values, paths, and session IDs

### Controller tests

Cover:

- hosted and ACP backend selection
- old conversation default to hosted
- backend immutability per conversation
- normalized stream updates entering history in order
- cancellation reason propagation
- no hosted retries for ACP
- no automatic prompt replay after tool activity
- permission decision routing
- ACP failure status and safe user-facing diagnostics
- hosted behavior regression coverage

### Persistence tests

Cover:

- serde compatibility with conversation data that lacks backend fields
- local ACP backend/session round-trip
- no secret-bearing fields
- ACP conversations remain non-cloud/shareable
- successful session load
- unsupported/rejected session load behavior

### Logged-out bootstrap tests

Cover:

- onboarding with account creation skipped keeps local Agent Mode available
- `AuthStateProvider` with no user can construct the local controller/history/action graph
- GUI root mounting does not start Warp authorization for the local backend
- TUI initialization creates a terminal session without `TuiLoginPhase::LoggedIn`
- Warp API failures or a fully blocked Warp API do not affect ACP startup or turns
- anonymous local ACP history survives restart
- optional later Warp login does not upload, re-key, merge, or delete anonymous ACP history
- selecting hosted functionality, and only hosted functionality, can initiate Warp login

### Security tests

Cover:

- executable and argv remain distinct
- shell metacharacters are passed as literal arguments
- launch confirmation invalidates after executable/argv change
- the child receives the reviewed baseline needed for browser-authenticated Codex credentials
- `OPENAI_API_KEY` and `CODEX_API_KEY` are absent from the child even when present in Warp's parent environment
- stderr and protocol errors are redacted
- no ACP prompt payload in telemetry
- MCP defaults to none and allowlist is exact
- workspace root canonicalization
- symlink escape attempts for any future client filesystem methods
- cancellation reaps process trees on Linux, macOS, and Windows

### GUI tests

Add a GUI integration test using the real subprocess path and deterministic fixture, not a direct history injection. Run it with no Warp auth token and Warp API access blocked. Verify:

- skipping Warp login reaches the local Agent surface without starting device authorization
- backend selection
- launch confirmation
- streaming text/reasoning/plan
- permission allow/deny
- cancellation
- adapter crash/error UI
- hosted-only action suppression for ACP conversations

A real Codex/ChatGPT test should be opt-in and manual because it needs local authentication and may consume allowance.

### TUI tests

Use render-to-lines tests for:

- logged-out startup renders the terminal/input rather than a mandatory Warp login placeholder
- no automatic Warp device-authorization transition
- backend selector
- active backend/status
- backend-aware model/config menu
- streamed text/reasoning/plan/tool rows
- permission pending/allowed/denied
- safe launch/auth/crash errors
- cancellation and completion

Then use the real fixture process with `./script/run-tui`. A live Codex test remains opt-in/manual.

### Validation commands during implementation

Start narrowly and expand by phase:

```sh
cargo test -p acp_client
cargo test -p warp response_stream
cargo test -p warp_tui backend_menu
cargo test -p warp_tui agent_block
cargo check -p warp -p warp_tui
./script/format
cargo clippy --workspace --all-targets --all-features --tests -- -D warnings
```

Before any branch update intended for review, run the repository-required `./script/format` and clippy command from `./script/presubmit`. Use the cross-platform cloud verification workflow once subprocess behavior exists.

## Acceptance criteria

The implementation is complete for the MVP when all of the following are true:

1. A fresh user can skip Warp account creation and reach usable local Agent Mode in both GUI and TUI without automatic Warp device authorization.
2. The user can choose Codex ACP for a new conversation in both surfaces.
3. Warp launches an explicitly approved `codex-acp` argv without a shell and without `OPENAI_API_KEY` or `CODEX_API_KEY`.
4. A browser-authenticated ChatGPT/Codex subscription session can answer prompts with no Warp token, user ID, subscription, credits, or reachable Warp API.
5. Text, reasoning, plans, tool activity, provider usage, and completion states render through native shared conversation models.
6. Follow-up turns reuse the same live ACP session.
7. ACP permission requests are actionable through shared GUI/TUI permission infrastructure and responses are correctly correlated.
8. Cancellation sends ACP cancellation and reliably reaps a non-cooperative child.
9. Restart behavior is honest: session load works when supported, otherwise the transcript is viewable but explicitly non-resumable.
10. Signing into Warp later is optional and does not upload or mutate existing ACP conversations; hosted conversations continue to behave as before.
11. ACP configuration/session data stays local and no secrets or raw adapter stderr enter logs, telemetry, settings sync, or cloud conversations.
12. MCP forwarding is off by default and exact-allowlist only when enabled.
13. Linux, macOS, and Windows process/path/cancellation checks pass.

## Risks and mitigations

### ACP SDK and adapter drift

**Risk:** Rust SDK `2.0.0` and TypeScript SDK `1.3.x` package versions do not directly express protocol compatibility, and the adapter may evolve.

**Mitigation:** Phase 0 tests the exact pinned adapter over the wire. Pin the known-good adapter in any fallback and add an explicit upgrade test process.

### Existing response stream is server-shaped

**Risk:** Forcing ACP into `warp_multi_agent_api::ResponseEvent` creates dummy server metadata and fragile branches.

**Mitigation:** Add a backend-neutral event seam, leave hosted retries/auth in the hosted adapter, and normalize once at the controller boundary.

### Duplicate side effects after failure

**Risk:** Restarting/replaying a prompt after Codex executed a command or edit can repeat side effects.

**Mitigation:** Never automatically replay after tool activity. Require explicit user restart/retry and use ACP session load only when supported.

### Permission deadlocks

**Risk:** An ACP request waits forever if the UI closes or the response channel is lost.

**Mitigation:** Track every request in the session actor, fail closed on cancellation/exit, and add bounded request lifetimes.

### Adapter process leaks

**Risk:** cancellation or app shutdown leaves Node/Codex descendants running.

**Mitigation:** ACP cancel, grace timeout, platform process-group/job-object termination where needed, unconditional wait/reap, and cross-platform tests.

### Secret exposure

**Risk:** auth, environment, MCP headers, stderr, or session metadata reaches logs or sync.

**Mitigation:** local-only config, a fixed reviewed environment baseline, explicit removal of OpenAI API-key variables, no raw stderr logs, structured redaction, no prompt payload telemetry, and dedicated leakage tests.

### Hidden Warp-account coupling

**Risk:** onboarding, TUI session creation, local persistence, execution profiles, or shared singleton initialization still assumes `AuthComplete` or a Warp user ID, making the nominally local backend unusable from a clean profile.

**Mitigation:** implement logged-out bootstrap first, test with no token and blocked Warp APIs, keep user-ID/cloud models lazy, and give local ACP data a stable anonymous device-local namespace.

### UI implies unsupported Warp features

**Risk:** users expect Share, Oz, Drive memory, passive suggestions, or computer use to work because the transcript looks native.

**Mitigation:** backend badge, capability-driven controls, disabled hosted-only actions with explanations, and the explicit feature matrix above.

### TUI/GUI behavior diverges

**Risk:** separate frontend implementations create different backend/session rules.

**Mitigation:** share backend selection, controller integration, event normalization, persistence, and permission broker. Keep only rendering and input controls frontend-specific.

## Jujutsu delivery plan

Keep the work as a readable stack rooted on `codex-warp`, moving the bookmark to the implementation tip as phases land. Suggested changes:

1. `Plan Codex ACP integration`
2. `Spike ACP SDK compatibility with Codex adapter`
3. `Enable logged-out local Agent bootstrap`
4. `Add backend-neutral agent turn streaming`
5. `Add local ACP process and session runtime`
6. `Persist ACP backend identity and sessions`
7. `Bridge ACP permissions into shared actions`
8. `Add GUI Codex ACP configuration and selector`
9. `Add TUI Codex ACP configuration and selector`
10. `Add ACP capabilities and cross-platform hardening`

Because this is a private fork feature, no upstream PR, changelog, public feature rollout, or server migration is required unless the fork's release process needs one.

## Decisions to lock after Phase 0

Phase 0 locked these answers from the spike and focused code audit:

1. **SDK compatibility:** yes for ACP V1 initialize, session lifecycle, prompts, streaming updates, permissions, mode changes, and cancellation. The optional unstable provider-routing capability is the one known typed-schema omission.
2. **Client capabilities:** none are mandatory for a basic text turn. Filesystem/terminal handlers, permissions, richer prompts, elicitation, and MCP are capability-driven additions, not bootstrap requirements.
3. **Restart/load:** yes. A fresh adapter process loads Codex's locally persisted thread, replays history, and accepts follow-ups. Failure to find/load that Codex thread is non-resumable; Warp must not recreate it by replaying prompts or tool side effects.
4. **Active auth:** standard ACP cannot prove it. Pinned `codex-acp` provides `authentication/status`, which returned `chat-gpt` in the API-key-free probe, but it is an adapter-specific extension. Clear key variables at exec and verify that extension when available.
5. **Configuration:** modes `read-only`/`agent`/`agent-full-access`; collaboration `default`/`plan`; dynamic account-specific models; model-specific reasoning efforts; fast mode `off`/`on`; and request-defined permission choices. The exact observed sample is recorded in the Phase 0 result above.
6. **Process topology:** the adapter can multiplex sessions, but MVP uses one process per conversation for isolation and simpler cleanup.
7. **Normalization:** agent message/thought, plan, tool call/update, usage, and completion map directly to the proposed backend-neutral turn events. User-history replay, available-command changes, session-info/config changes, and adapter extension metadata need separate controller/session handling rather than being forced into hosted response events.
8. **Persistence:** yes, without a SQLite migration. `agent_conversations.conversation_data` already stores serde JSON in `AgentConversationData`; adding defaulted, optional backend identity/session fields is backward compatible. The `summary` column remains task-derived. All struct literals and restore/write paths must be updated together in Phase 3.
9. **Logged-out initialization:** local conversation loading already starts independently of auth, while cloud conversation loading starts on `AuthComplete`. GUI terminal and `BlocklistAIController` construction are not intrinsically auth-gated, but onboarding/AI eligibility and hosted send paths still assume Warp account state. The TUI is explicitly hard-gated in `crates/warp_tui/src/session.rs`: it creates its first terminal only in `LoggedIn`, shows auth and clears sessions on `LoggedOut`, and names the constructor `create_terminal_session_after_login`. Phase 1 must make terminal/local-Agent bootstrap account-independent, retain login only for hosted/cloud services, and keep user-ID/server models lazy or inert.

These decisions come from the pinned adapter probe, pinned adapter source where noted, and current Warp code—not assumptions copied from the older prototype.
