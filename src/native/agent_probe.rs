//! Installed Agent CLI discovery and `hc` template listing for New Session.
//!
//! Reuses Apache-2.0 `herdr-app` shell probe patterns via [`yard_core::programs`].

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};

/// One `hc` template shown in New Session advanced options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateItem {
    pub name: String,
    pub description: String,
}

const MACHINE_EXEC_TIMEOUT: Duration = Duration::from_secs(15);

/// Detect installed Agent CLIs locally or on another `hc` machine.
///
/// `client` must be captured from `hc_hub().client()` on the engine thread
/// before moving this call onto a background worker thread (`HUB` is
/// thread-local and tied to the reactive runtime).
///
/// Local Windows runs `powershell.exe -NoLogo -Command` directly with
/// `CREATE_NO_WINDOW` instead of relying on an inherited `SHELL`, so the user's
/// PATH is found cleanly without a console window. Local Unix runs the POSIX
/// probe through `sh`, which loads `$SHELL -lic` and falls back to `/bin/sh -c`.
pub fn probe_installed_agents(
    client: Option<Arc<yard_hc::HcClient>>,
    on_host: Option<&str>,
) -> Result<Vec<yard_core::programs::DetectedAgent>, String> {
    let cmds = yard_core::programs::startable_commands();
    let installed = match on_host {
        Some(machine) => {
            let client = client.ok_or_else(|| "herdr-core is not connected".to_owned())?;
            probe_on_machine(&client, machine, &cmds)?
        }
        None => probe_local(&cmds)?,
    };
    Ok(yard_core::programs::merge_detected(&installed))
}

fn probe_on_machine(
    client: &yard_hc::HcClient,
    machine: &str,
    cmds: &[String],
) -> Result<Vec<String>, String> {
    let result = client.call(
        "machine.exec",
        json!({
            "on": machine,
            "argv": yard_core::programs::remote_check_posix_argv(cmds),
        }),
        MACHINE_EXEC_TIMEOUT,
    );
    let (exec, target) = match result {
        Ok(exec) => {
            let stderr = decode_exec_field(&exec, "stderr").unwrap_or_default();
            if stderr.contains("cannot start sh") {
                let exec = machine_exec_powershell(client, machine, cmds)?;
                (exec, format!("{machine} (powershell)"))
            } else {
                (exec, machine.to_owned())
            }
        }
        Err(err) if err.contains("cannot start sh") => {
            let exec = machine_exec_powershell(client, machine, cmds)?;
            (exec, format!("{machine} (powershell)"))
        }
        Err(err) => return Err(err),
    };
    decode_and_parse(&exec, cmds, &target)
}

fn machine_exec_powershell(
    client: &yard_hc::HcClient,
    machine: &str,
    cmds: &[String],
) -> Result<Value, String> {
    let mut argv = vec!["powershell.exe".to_owned()];
    argv.extend(yard_core::programs::remote_check_ps_args(cmds));
    client.call(
        "machine.exec",
        json!({ "on": machine, "argv": argv }),
        MACHINE_EXEC_TIMEOUT,
    )
}

fn decode_and_parse(exec: &Value, cmds: &[String], target: &str) -> Result<Vec<String>, String> {
    let stdout = decode_exec_field(exec, "stdout")?;
    let stderr = decode_exec_field(exec, "stderr").unwrap_or_default();
    if exec.get("timed_out").and_then(Value::as_bool) == Some(true) {
        return Err(format!(
            "could not check installed agents on {target} (timed out): {}",
            stderr.trim()
        ));
    }
    if exec.get("code").and_then(Value::as_i64) != Some(0) {
        let code = exec
            .get("code")
            .map(Value::to_string)
            .unwrap_or_else(|| "null".to_owned());
        return Err(format!(
            "could not check installed agents on {target} (exit {code}): {}",
            stderr.trim()
        ));
    }
    yard_core::programs::parse_installed_output(cmds, &stdout)
}

fn decode_exec_field(exec: &Value, field: &str) -> Result<String, String> {
    let encoded = exec
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("machine.exec result missing `{field}`"))?;
    let bytes = yard_backend::decode_base64_standard(encoded)
        .map_err(|err| format!("machine.exec `{field}` is not valid base64: {err}"))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Wait for a child with a hard timeout, killing it on expiry, and collect
/// its piped stdout/stderr.
fn wait_with_timeout(
    mut child: std::process::Child,
    timeout: Duration,
) -> Result<std::process::Output, String> {
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "local agent probe timed out after {}s",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(err) => return Err(format!("local agent probe wait failed: {err}")),
        }
    };
    use std::io::Read;
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    if let Some(mut out) = child.stdout.take() {
        let _ = out.read_to_end(&mut stdout);
    }
    if let Some(mut err) = child.stderr.take() {
        let _ = err.read_to_end(&mut stderr);
    }
    Ok(std::process::Output {
        status,
        stdout,
        stderr,
    })
}

#[cfg(windows)]
fn probe_local(cmds: &[String]) -> Result<Vec<String>, String> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let child = Command::new("powershell.exe")
        .args(yard_core::programs::remote_check_ps_args(cmds))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|err| format!("failed to launch powershell.exe: {err}"))?;
    let output = wait_with_timeout(child, MACHINE_EXEC_TIMEOUT)?;
    if !output.status.success() {
        return Err(format!(
            "could not check installed agents locally (exit {}): {}",
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    yard_core::programs::parse_installed_output(cmds, &stdout)
}

#[cfg(not(windows))]
fn probe_local(cmds: &[String]) -> Result<Vec<String>, String> {
    use std::process::{Command, Stdio};

    // `remote_check_posix_argv` loads `$SHELL -lic` and falls back to
    // `/bin/sh -c` for shells that do not accept POSIX syntax.
    let argv = yard_core::programs::remote_check_posix_argv(cmds);
    let child = Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("failed to launch {}: {err}", argv[0]))?;
    let output = wait_with_timeout(child, MACHINE_EXEC_TIMEOUT)?;
    if !output.status.success() {
        return Err(format!(
            "could not check installed agents locally (exit {}): {}",
            output.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    yard_core::programs::parse_installed_output(cmds, &stdout)
}

/// List `hc` templates for the connected `herdr-core`.
///
/// `templates.list` has no host/machine parameter in `herdr-core`, so
/// `on_host` is accepted for API symmetry and ignored.
pub fn list_templates(
    client: Option<Arc<yard_hc::HcClient>>,
    _on_host: Option<&str>,
) -> Result<Vec<TemplateItem>, String> {
    let client = client.ok_or_else(|| "herdr-core is not connected".to_owned())?;
    let value = client.templates_list()?;
    let mut items = Vec::new();
    if let Some(templates) = value.get("templates").and_then(Value::as_array) {
        for template in templates {
            let name = template
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let description = template
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned();
            items.push(TemplateItem {
                name: name.to_owned(),
                description,
            });
        }
    }
    Ok(items)
}
