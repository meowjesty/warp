use std::env;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{ExitStatus, Stdio};
use std::task::{Context, Poll, ready};
use std::time::Duration;

use agent_client_protocol::{Agent, Client, ConnectTo, Error, Lines};
use async_process::{Child, ChildStderr, ChildStdin, ChildStdout};
use futures::future::{Either, select};
use futures::io::{AsyncBufRead, AsyncReadExt, AsyncWriteExt, BufReader};
use futures::{FutureExt, Stream};

use crate::AcpError;

const STDERR_BUFFER_SIZE: usize = 8 * 1024;
const MAX_PROTOCOL_FRAME_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const PROCESS_ERROR_CODE: i32 = -32099;

/// The non-launching result of resolving an ACP adapter executable.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AcpExecutableReadiness {
    /// The executable passed the same resolution and file checks used at launch.
    Ready { resolved_path: PathBuf },
    /// No executable file could be securely resolved.
    NotFound,
}

/// Checks whether an ACP adapter executable can be securely resolved without
/// launching it.
///
/// Explicit paths must identify an executable file. Bare names are searched in
/// the current process's `PATH`, ignoring relative entries. A `Ready` result is
/// a point-in-time filesystem check; the launch path resolves and checks the
/// executable again before spawning it.
#[must_use]
pub fn executable_readiness(executable: impl AsRef<Path>) -> AcpExecutableReadiness {
    let path = env::var_os("PATH").unwrap_or_default();
    executable_readiness_with_path(executable.as_ref(), &path)
}

struct CappedLines<R> {
    reader: R,
    buffer: Vec<u8>,
    finished: bool,
}

impl<R> CappedLines<R> {
    fn new(reader: R) -> Self {
        Self {
            reader,
            buffer: Vec::new(),
            finished: false,
        }
    }

    fn append(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        if self.buffer.len().saturating_add(bytes.len()) > MAX_PROTOCOL_FRAME_BYTES {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "ACP protocol frame exceeded the configured size limit",
            ));
        }
        self.buffer.extend_from_slice(bytes);
        Ok(())
    }

    fn take_line(&mut self) -> std::io::Result<String> {
        if self.buffer.last() == Some(&b'\r') {
            self.buffer.pop();
        }
        let bytes = std::mem::take(&mut self.buffer);
        String::from_utf8(bytes).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "ACP protocol frame was not valid UTF-8",
            )
        })
    }
}

impl<R: AsyncBufRead + Unpin> Stream for CappedLines<R> {
    type Item = std::io::Result<String>;

    fn poll_next(mut self: Pin<&mut Self>, ctx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        if self.finished {
            return Poll::Ready(None);
        }

        loop {
            let available = match ready!(Pin::new(&mut self.reader).poll_fill_buf(ctx)) {
                Ok(available) => available,
                Err(error) => {
                    self.finished = true;
                    return Poll::Ready(Some(Err(error)));
                }
            };
            if available.is_empty() {
                self.finished = true;
                return if self.buffer.is_empty() {
                    Poll::Ready(None)
                } else {
                    Poll::Ready(Some(self.take_line()))
                };
            }

            let newline = available.iter().position(|byte| *byte == b'\n');
            let consumed = newline.map_or(available.len(), |index| index + 1);
            let content_len = newline.unwrap_or(available.len());
            let content = available[..content_len].to_vec();
            Pin::new(&mut self.reader).consume(consumed);
            if let Err(error) = self.append(&content) {
                self.finished = true;
                return Poll::Ready(Some(Err(error)));
            }
            if newline.is_some() {
                return Poll::Ready(Some(self.take_line()));
            }
        }
    }
}

pub(crate) struct ProcessTransport {
    stdin: ChildStdin,
    stdout: ChildStdout,
    stderr: ChildStderr,
    child: Child,
    shutdown_grace: Duration,
}

impl ProcessTransport {
    pub(crate) fn spawn(
        executable: &Path,
        args: &[String],
        cwd: &Path,
        shutdown_grace: Duration,
    ) -> Result<Self, AcpError> {
        let executable = match executable_readiness(executable) {
            AcpExecutableReadiness::Ready { resolved_path } => resolved_path,
            AcpExecutableReadiness::NotFound => return Err(AcpError::launch()),
        };
        let mut command = command::r#async::Command::new_with_process_group(executable);
        command.env_clear();
        for (name, value) in reviewed_environment() {
            command.env(name, value);
        }
        command
            .args(args)
            .current_dir(cwd)
            .env_remove("OPENAI_API_KEY")
            .env_remove("CODEX_API_KEY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|error| {
            AcpError::new(
                crate::AcpErrorKind::Launch,
                format!("failed to launch the ACP adapter ({:?})", error.kind()),
            )
        })?;
        let stdin = child.stdin.take().ok_or_else(AcpError::launch)?;
        let stdout = child.stdout.take().ok_or_else(AcpError::launch)?;
        let stderr = child.stderr.take().ok_or_else(AcpError::launch)?;

        Ok(Self {
            stdin,
            stdout,
            stderr,
            child,
            shutdown_grace,
        })
    }
}

fn executable_readiness_with_path(executable: &Path, path: &OsStr) -> AcpExecutableReadiness {
    let resolved_path = if executable.components().count() > 1 {
        let resolved = if executable.is_absolute() {
            executable.to_path_buf()
        } else if let Ok(resolved) = executable.canonicalize() {
            resolved
        } else {
            return AcpExecutableReadiness::NotFound;
        };
        is_executable_file(&resolved).then_some(resolved)
    } else {
        resolve_executable_in_path(executable, path)
    };

    match resolved_path {
        Some(resolved_path) => AcpExecutableReadiness::Ready { resolved_path },
        None => AcpExecutableReadiness::NotFound,
    }
}

fn resolve_executable_in_path(executable: &Path, path: &OsStr) -> Option<PathBuf> {
    env::split_paths(path)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(executable))
        .find(|candidate| is_executable_file(candidate))
}

fn is_executable_file(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        path.metadata()
            .is_ok_and(|metadata| metadata.permissions().mode() & 0o111 != 0)
    }

    #[cfg(not(unix))]
    {
        true
    }
}

fn reviewed_environment() -> Vec<(OsString, OsString)> {
    env::vars_os()
        .filter_map(|(name, value)| {
            if !is_allowed_environment_variable(&name) {
                return None;
            }
            if name.to_string_lossy().eq_ignore_ascii_case("PATH") {
                return reviewed_path(&value).map(|value| (name, value));
            }
            Some((name, value))
        })
        .collect()
}

fn reviewed_path(path: &OsStr) -> Option<OsString> {
    env::join_paths(env::split_paths(path).filter(|directory| directory.is_absolute())).ok()
}

fn is_allowed_environment_variable(name: &OsStr) -> bool {
    let name = name.to_string_lossy().to_ascii_uppercase();
    matches!(
        name.as_str(),
        "PATH"
            | "HOME"
            | "USERPROFILE"
            | "APPDATA"
            | "LOCALAPPDATA"
            | "PROGRAMDATA"
            | "SYSTEMROOT"
            | "WINDIR"
            | "TMPDIR"
            | "TMP"
            | "TEMP"
            | "CODEX_HOME"
            | "LANG"
            | "LANGUAGE"
            | "LC_ALL"
            | "SSL_CERT_FILE"
            | "SSL_CERT_DIR"
            | "NODE_EXTRA_CA_CERTS"
            | "HTTP_PROXY"
            | "HTTPS_PROXY"
            | "NO_PROXY"
            | "DBUS_SESSION_BUS_ADDRESS"
            | "XDG_CONFIG_HOME"
            | "XDG_DATA_HOME"
            | "XDG_CACHE_HOME"
            | "XDG_RUNTIME_DIR"
    )
}

struct ChildGuard {
    child: Child,
}

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self { child }
    }

    async fn wait(&mut self) -> std::io::Result<ExitStatus> {
        self.child.status().await
    }

    fn terminate(&mut self) {
        #[cfg(unix)]
        {
            let pid = self.child.id();
            if let Ok(pid) = i32::try_from(pid) {
                // SAFETY: a negative PID addresses the process group created at spawn.
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                }
            }
        }

        let _ = self.child.kill();
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        self.terminate();
    }
}

impl ConnectTo<Client> for ProcessTransport {
    async fn connect_to(self, client: impl ConnectTo<Agent>) -> Result<(), Error> {
        let Self {
            stdin,
            stdout,
            stderr,
            child,
            shutdown_grace,
        } = self;

        let incoming = CappedLines::new(BufReader::new(stdout));
        let outgoing = futures::sink::unfold(stdin, async move |mut writer, line: String| {
            writer.write_all(line.as_bytes()).await?;
            writer.write_all(b"\n").await?;
            writer.flush().await?;
            Ok::<_, std::io::Error>(writer)
        });

        let protocol =
            ConnectTo::<Client>::connect_to(Lines::new(outgoing, incoming), client).boxed();
        let stderr = drain_stderr(stderr).boxed();
        let main = run_process(protocol, ChildGuard::new(child), shutdown_grace).boxed();

        match select(main, stderr).await {
            Either::Left((result, _)) => result,
            Either::Right(((), main)) => main.await,
        }
    }
}

async fn run_process(
    protocol: futures::future::BoxFuture<'static, Result<(), Error>>,
    mut child: ChildGuard,
    shutdown_grace: Duration,
) -> Result<(), Error> {
    enum RaceResult {
        Protocol(Result<(), Error>),
        Child(std::io::Result<ExitStatus>),
    }

    let race_result = {
        let child_wait = child.wait().boxed();
        match select(protocol, child_wait).await {
            Either::Left((protocol_result, _)) => RaceResult::Protocol(protocol_result),
            Either::Right((status, _)) => RaceResult::Child(status),
        }
    };

    match race_result {
        RaceResult::Protocol(protocol_result) => {
            let cleanup_result = finish_after_protocol(&mut child, shutdown_grace).await;
            combine_protocol_and_cleanup(protocol_result, cleanup_result)
        }
        RaceResult::Child(status) => {
            let status = status.map_err(|_| process_error("failed to wait for the ACP adapter"))?;
            child.terminate();
            if status.success() {
                Ok(())
            } else {
                Err(process_error("ACP adapter process exited unsuccessfully"))
            }
        }
    }
}

fn combine_protocol_and_cleanup(
    protocol_result: Result<(), Error>,
    cleanup_result: Result<(), Error>,
) -> Result<(), Error> {
    cleanup_result.and(protocol_result)
}

fn process_error(message: &'static str) -> Error {
    Error::new(PROCESS_ERROR_CODE, message)
}

async fn finish_after_protocol(
    child: &mut ChildGuard,
    shutdown_grace: Duration,
) -> Result<(), Error> {
    let status = {
        let wait = child.wait().boxed();
        let timer = FutureExt::boxed(async_io::Timer::after(shutdown_grace));
        match select(wait, timer).await {
            Either::Left((status, _)) => Some(status),
            Either::Right((_, _)) => None,
        }
    };

    if let Some(status) = status {
        let status = status.map_err(|_| process_error("failed to wait for the ACP adapter"))?;
        if status.success() {
            Ok(())
        } else {
            Err(process_error("ACP adapter process exited unsuccessfully"))
        }
    } else {
        child.terminate();
        let wait = child.wait().boxed();
        let timer = FutureExt::boxed(async_io::Timer::after(shutdown_grace));
        match select(wait, timer).await {
            Either::Left((status, _)) => {
                status.map_err(|_| process_error("failed to reap the ACP adapter"))?;
                Ok(())
            }
            Either::Right((_, _)) => Err(process_error(
                "ACP adapter process did not terminate within the shutdown timeout",
            )),
        }
    }
}

/// Drain stderr continuously while retaining no adapter-controlled text.
///
/// A fixed-size read buffer bounds memory use. Discarding the contents is the
/// strongest sanitization policy and prevents stderr from reaching errors,
/// logs, telemetry, or callers.
async fn drain_stderr(mut stderr: ChildStderr) {
    let mut buffer = [0_u8; STDERR_BUFFER_SIZE];
    loop {
        match stderr.read(&mut buffer).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

#[cfg(test)]
#[path = "process_tests.rs"]
mod tests;
