//! Remote workspace connectivity: SSH, remote command execution, file transfer,
//! incremental working-tree sync, 15+ IDE launchers, and port forwarding/preview.
//!
//! Security invariants:
//! * API-supplied `ssh` / `remoteSsh` strings are never passed to a local shell.
//!   `SshEndpoint` rejects shell metacharacters (including `#` comments), control
//!   bytes, leading-dash host/user names, and unsafe OpenSSH options before tokenizing
//!   with `shlex::split`.
//! * Host keys live in `~/.cnb/known_hosts` (`$CNB_CONFIG_DIR/known_hosts`) with
//!   `StrictHostKeyChecking=accept-new` and `ssh-keygen -lf` verification against
//!   `CNB_SSH_FINGERPRINT` for official CNB gateways.

mod endpoint;
mod ide;
mod port;
mod ssh;
mod sync;

pub use ide::{CodeArgs, OpenArgs, open_ide_detail, run_code, run_open};
pub use port::{PortsArgs, run_ports};
pub use ssh::{CpArgs, ExecArgs, SshArgs, run_cp, run_exec, run_ssh, ssh_into_detail};
pub use sync::{SyncArgs, run_sync};
