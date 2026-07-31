# This file is written directly into an interactive Nushell session when Warp
# detects a newly launched subshell.
hide-env --ignore-errors WARP_BOOTSTRAPPED
$env.WARP_IS_SUBSHELL = "1"
$env.WARP_SESSION_ID = "@@WARP_SESSION_ID@@"
let _hostname = (try { ^hostname | str trim } catch { "" })
let _user = (try { ^whoami | str trim } catch { ($env.USER? | default "") })
$env.WARP_USING_WINDOWS_CON_PTY = "@@USING_CON_PTY_BOOLEAN@@"
let _msg = ({ hook: "InitShell", value: { session_id: ($env.WARP_SESSION_ID | into int), shell: "nu", user: $_user, hostname: $_hostname, is_subshell: true, wsl_name: ($env.WSL_DISTRO_NAME? | default "") } } | to json -r | ^od -An -v -tx1 | ^tr -d ' \n')
if $env.WARP_USING_WINDOWS_CON_PTY == "true" { print -n $"(ansi escape)]9278;d;($_msg)(char bel)" } else { print -n $"(ansi escape)P$d($_msg)(ansi escape)\\" }
