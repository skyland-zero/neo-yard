//! Thin wrapper around [`yard_hc::HcClient`] for mobile hosts.
//!
//! Only real `HcClient` methods are used directly (`terminal_list`,
//! `server_status`, `terminal_label`, `events_subscribe`, `close`, `call`,
//! ...). Methods such as `terminal.send` / `terminal.keys` /
//! `terminal.interrupt` are forwarded through `HcClient::call`.

use crate::ssh::{
    ChannelIo, SshConnection, DEFAULT_HC_COMMAND, run_with_channel_timeout,
};
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;
use yard_hc::{Attached, HcClient, StreamEvent};

/// Default timeout for forwarded JSON-RPC calls.
pub const DEFAULT_HC_RPC_TIMEOUT: Duration = Duration::from_secs(5);
/// Deadline for the framed `hello` handshake over a fresh SSH exec channel.
pub const HC_HELLO_TIMEOUT: Duration = Duration::from_secs(8);

/// Mobile-facing wrapper around a framed `hc connect` client.
pub struct MobileHcClient {
    client: Arc<HcClient>,
    channel: Option<ChannelIo>,
    connection_id: Option<u64>,
}

impl MobileHcClient {
    /// Attach to a remote `hc connect` exec channel (default: `"hc connect"`).
    pub fn attach_ssh(ssh: &SshConnection, remote_hc_cmd: Option<&str>) -> Result<Self, String> {
        let command = remote_hc_cmd
            .map(str::trim)
            .filter(|cmd| !cmd.is_empty())
            .unwrap_or(DEFAULT_HC_COMMAND);
        let (reader, writer, channel) = ssh.open_exec_io(command)?;
        match run_with_channel_timeout(&channel, HC_HELLO_TIMEOUT, "hc connect hello", || {
            HcClient::from_io(reader, writer)
        }) {
            Ok(client) => Ok(Self {
                client,
                channel: Some(channel),
                connection_id: Some(ssh.instance_id()),
            }),
            Err(err) => {
                let status = channel.exit_status();
                let stderr = channel.stderr_text();
                let detail = stderr.trim();
                channel.close();
                if status == Some(127) || detail.contains("hc not found") {
                    return Err(
                        "hc not found on remote host (checked PATH and ~/.local/bin/hc)"
                            .to_owned(),
                    );
                }
                if let Some(code) = status.filter(|code| *code != 0) {
                    return Err(if detail.is_empty() {
                        format!("hc connect exited with status {code}")
                    } else {
                        format!("hc connect exited with status {code}: {detail}")
                    });
                }
                Err(err)
            }
        }
    }

    /// Attach with the default `hc connect` command.
    pub fn attach_ssh_default(ssh: &SshConnection) -> Result<Self, String> {
        Self::attach_ssh(ssh, None)
    }

    /// Wrap an already constructed [`HcClient`].
    pub fn from_client(client: Arc<HcClient>) -> Self {
        Self {
            client,
            channel: None,
            connection_id: None,
        }
    }

    /// Build a client over arbitrary blocking IO (used by tests and adapters).
    pub fn from_io<R, W>(reader: R, writer: W) -> Result<Self, String>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        let client = HcClient::from_io(reader, writer)?;
        Ok(Self {
            client,
            channel: None,
            connection_id: None,
        })
    }

    /// Wrap a client that is backed by a [`ChannelIo`] handle.
    pub fn from_io_with_channel<R, W>(
        reader: R,
        writer: W,
        channel: ChannelIo,
    ) -> Result<Self, String>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        match HcClient::from_io(reader, writer) {
            Ok(client) => Ok(Self {
                client,
                channel: Some(channel),
                connection_id: None,
            }),
            Err(err) => {
                channel.close();
                Err(err)
            }
        }
    }

    /// Underlying framed client.
    pub fn inner(&self) -> &Arc<HcClient> {
        &self.client
    }

    /// SSH connection instance that owns this client, if attached over SSH.
    pub fn connection_id(&self) -> Option<u64> {
        self.connection_id
    }

    /// Whether the framed client or its SSH exec channel has closed.
    pub fn is_closed(&self) -> bool {
        self.client.is_closed()
            || self
                .channel
                .as_ref()
                .is_some_and(crate::ssh::ChannelIo::is_closed)
    }

    /// Hello metadata returned during the framed handshake.
    pub fn hello(&self) -> &Value {
        self.client.hello()
    }

    /// Forward any `herdr-core` JSON-RPC method with the default timeout.
    pub fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.call_with_timeout(method, params, DEFAULT_HC_RPC_TIMEOUT)
    }

    /// Forward any `herdr-core` JSON-RPC method with an explicit timeout.
    pub fn call_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, String> {
        self.client.call(method, params, timeout)
    }

    /// List terminals (`terminal.list`).
    pub fn list(&self) -> Result<Value, String> {
        self.client.terminal_list()
    }

    /// List `hc` templates (`templates.list`).
    pub fn templates_list(&self) -> Result<Value, String> {
        self.client.templates_list()
    }

    /// Launch a terminal from a full [`yard_hc::TerminalRunSpec`] (`terminal.run`).
    pub fn run_spec(&self, spec: &yard_hc::TerminalRunSpec) -> Result<Value, String> {
        self.client.terminal_run_spec(spec)
    }

    /// Server status (`server.status`).
    pub fn status(&self) -> Result<Value, String> {
        self.client.server_status()
    }

    /// Send text to a terminal (`terminal.send`).
    pub fn send(&self, address: &str, text: &str) -> Result<Value, String> {
        self.call(
            "terminal.send",
            json!({ "terminal": address, "text": text }),
        )
    }

    /// Send raw keys to a terminal (`terminal.keys`).
    ///
    /// `keys` must be a JSON array of key names (herdr-core rejects a bare string).
    pub fn keys(&self, address: &str, keys: Value) -> Result<Value, String> {
        self.call(
            "terminal.keys",
            json!({ "terminal": address, "keys": keys }),
        )
    }

    /// Send one key in `keys.json` syntax (for example `"escape"` or `"ctrl+c"`).
    pub fn keys_name(&self, address: &str, key: &str) -> Result<Value, String> {
        self.keys(address, json!([key]))
    }

    /// Send one key followed by Enter (for example `"y"` / `"n"` approvals).
    pub fn keys_then_enter(&self, address: &str, key: &str) -> Result<(), String> {
        self.keys(address, json!([key, "enter"]))?;
        Ok(())
    }

    /// Interrupt the current agent turn (`terminal.interrupt`).
    pub fn interrupt(&self, address: &str) -> Result<Value, String> {
        self.call("terminal.interrupt", json!({ "terminal": address }))
    }

    /// Read terminal text (`terminal.read`).
    pub fn read(&self, address: &str) -> Result<Value, String> {
        self.client.terminal_read(address)
    }

    /// Read the plain terminal text payload (`{ "text": "..." }`).
    pub fn read_text(&self, address: &str) -> Result<String, String> {
        let value = self.read(address)?;
        Ok(value
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned())
    }

    /// Update terminal labels (`terminal.label`), e.g. `herdr.seen` / `herdr.pinned`.
    pub fn label(&self, address: &str, labels: Value) -> Result<Value, String> {
        self.client.terminal_label(address, labels)
    }

    /// Set a single terminal label (`terminal.label`).
    pub fn set_label(&self, address: &str, name: &str, value: &str) -> Result<Value, String> {
        self.label(address, json!({ name: value }))
    }

    /// Kill a terminal (`terminal.kill`).
    pub fn kill(&self, address: &str) -> Result<Value, String> {
        self.client.terminal_kill(address)
    }

    /// Attach to a terminal stream (`terminal.attach`).
    pub fn attach(
        &self,
        terminal: &str,
        cols: u16,
        rows: u16,
        history: u32,
        display: Value,
    ) -> Result<Attached, String> {
        self.client
            .terminal_attach(terminal, cols, rows, history, display)
    }

    /// Subscribe to `events.subscribe` notifications.
    pub fn events(&self) -> Result<(u32, Value, Receiver<StreamEvent>), String> {
        self.client.events_subscribe()
    }

    /// Close the framed client and its SSH exec channel.
    pub fn close(&self) {
        self.client.close();
        if let Some(channel) = &self.channel {
            channel.close();
        }
    }
}

impl Drop for MobileHcClient {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh::ChannelIo;
    use std::time::Duration;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    fn test_runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .enable_all()
            .build()
            .expect("build test runtime")
    }

    #[test]
    fn mobile_hc_client_wrappers_over_channel_io() {
        let runtime = test_runtime();
        let (client_stream, server_stream) = tokio::io::duplex(64 * 1024);
        let (reader, writer, io) = ChannelIo::from_stream(client_stream, runtime.handle());

        let server_task = runtime.spawn(async move {
            let (read_half, mut write_half) = tokio::io::split(server_stream);
            let mut buffered = BufReader::new(read_half);
            let mut hello_line = String::new();
            buffered.read_line(&mut hello_line).await.unwrap();
            write_half
                .write_all(b"{\"jsonrpc\":\"2.0\",\"id\":0,\"result\":{\"server\":\"hc-test\"}}\n")
                .await
                .unwrap();
            write_half.flush().await.unwrap();

            loop {
                let mut header = [0u8; yard_hc::FRAME_HEADER_LEN];
                if buffered.read_exact(&mut header).await.is_err() {
                    break;
                }
                let len = u32::from_le_bytes(header[5..9].try_into().unwrap()) as usize;
                let mut payload = vec![0u8; len];
                buffered.read_exact(&mut payload).await.unwrap();
                let request: Value = serde_json::from_slice(&payload).unwrap();
                let method = request["method"].as_str().unwrap_or_default().to_owned();
                let reply = match method.as_str() {
                    "terminal.list" => json!({ "method": method, "terminals": [] }),
                    "server.status" => json!({ "method": method, "status": "ok" }),
                    "templates.list" => json!({ "method": method, "templates": [] }),
                    "terminal.run" => json!({
                        "method": method,
                        "address": "t9",
                        "params": request["params"],
                    }),
                    "terminal.label" => {
                        json!({ "method": method, "labels": request["params"]["labels"] })
                    }
                    _ => json!({ "method": method, "params": request["params"] }),
                };
                let body = json!({ "jsonrpc": "2.0", "id": request["id"], "result": reply });
                let frame =
                    yard_hc::encode_frame(0, yard_hc::FRAME_DATA, body.to_string().as_bytes());
                write_half.write_all(&frame).await.unwrap();
                write_half.flush().await.unwrap();
            }
        });

        let client = MobileHcClient::from_io(reader, writer).expect("from_io");
        assert!(!client.is_closed());
        assert_eq!(client.hello()["server"], "hc-test");
        assert_eq!(client.list().expect("list")["method"], "terminal.list");
        assert_eq!(client.status().expect("status")["method"], "server.status");

        let sent = client.send("t1", "hello").expect("send");
        assert_eq!(sent["method"], "terminal.send");
        assert_eq!(sent["params"]["text"], "hello");

        let keys = client.keys_name("t1", "y").expect("keys");
        assert_eq!(keys["method"], "terminal.keys");
        assert_eq!(keys["params"]["keys"], json!(["y"]));

        let keys = client.keys_name("t1", "up").expect("keys up");
        assert_eq!(keys["params"]["keys"], json!(["up"]));

        let keys = client.keys("t1", json!(["y", "enter"])).expect("keys seq");
        assert_eq!(keys["params"]["keys"], json!(["y", "enter"]));

        let interrupted = client.interrupt("t1").expect("interrupt");
        assert_eq!(interrupted["method"], "terminal.interrupt");

        let labelled = client
            .label("t1", json!({ "herdr.seen": "3" }))
            .expect("label");
        assert_eq!(labelled["labels"]["herdr.seen"], "3");

        let custom = client
            .call_with_timeout("custom.echo", json!({ "x": 1 }), Duration::from_secs(5))
            .expect("call");
        assert_eq!(custom["method"], "custom.echo");
        assert_eq!(custom["params"]["x"], 1);

        let templates = client.templates_list().expect("templates.list");
        assert_eq!(templates["method"], "templates.list");
        assert_eq!(templates["templates"], json!([]));

        let spec = yard_hc::TerminalRunSpec {
            argv: vec!["claude".into()],
            labels: json!({ "neo-yard.source": "mobile-test" }),
            keep: true,
            name: Some("t9".into()),
            no_parent: true,
            ..yard_hc::TerminalRunSpec::default()
        };
        let run = client.run_spec(&spec).expect("terminal.run");
        assert_eq!(run["method"], "terminal.run");
        assert_eq!(run["address"], "t9");
        assert_eq!(run["params"]["argv"][0], "claude");
        assert_eq!(run["params"]["labels"]["neo-yard.source"], "mobile-test");
        assert_eq!(run["params"]["keep"], true);
        assert_eq!(run["params"]["name"], "t9");
        assert_eq!(run["params"]["no_parent"], true);

        client.close();
        assert!(client.is_closed());
        io.close();
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(2), server_task)
                .await
                .expect("hc wrapper server task should finish")
                .expect("hc wrapper server task join");
        });
    }
}
