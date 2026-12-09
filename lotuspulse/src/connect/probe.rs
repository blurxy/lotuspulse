use super::{NO_WINDOW, Registration};
use lotuspulse_core::Result;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    os::windows::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

struct Process(Child);

impl Process {
    fn wait(&mut self, timeout: Duration) -> Result<()> {
        let limit = Instant::now() + timeout;
        loop {
            if let Some(status) = self.0.try_wait()? {
                return if status.success() {
                    Ok(())
                } else {
                    Err("The command returned an error.".into())
                };
            }
            if Instant::now() >= limit {
                return Err("The command timed out.".into());
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

pub fn run_cli(command: &mut Command) -> Result<()> {
    Process(
        command
            .creation_flags(NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    )
    .wait(Duration::from_secs(10))
}

pub fn status(exe: &Path, registration: &Registration) -> Result<()> {
    if !registration.plain_environment {
        return Err("The client supplies a custom working directory or environment. Check lotus_status in that client.".into());
    }
    let args = &registration.args;
    if !args.is_empty()
        && !(args.len() == 2 && args[0] == "--data-directory" && Path::new(&args[1]).is_absolute())
    {
        return Err("The LotusPulse command uses unsupported arguments.".into());
    }
    if !exe.is_file() {
        return Err("The installed LotusPulse MCP executable is missing.".into());
    }
    let mut process = Process(
        Command::new(exe)
            .args(args)
            .creation_flags(NO_WINDOW)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Could not start the packaged LotusPulse MCP.")?,
    );
    let mut input = process.0.stdin.take().ok_or("Missing MCP input pipe.")?;
    let output = process.0.stdout.take().ok_or("Missing MCP output pipe.")?;
    let (send, receive) = mpsc::sync_channel(4);
    thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            let response = line
                .ok()
                .and_then(|line| serde_json::from_str::<Value>(&line).ok());
            if send.send(response).is_err() {
                break;
            }
        }
    });

    let mut send = |request: Value| -> Result<()> {
        serde_json::to_writer(&mut input, &request)?;
        input.write_all(b"\n")?;
        input.flush()?;
        Ok(())
    };
    let wait = |id| -> Result<Value> {
        let limit = Instant::now() + Duration::from_secs(5);
        loop {
            let value = receive
                .recv_timeout(limit.saturating_duration_since(Instant::now()))
                .map_err(|_| "lotus_status did not answer within five seconds.")?
                .ok_or("Invalid response from the packaged MCP.")?;
            if value.get("id").and_then(Value::as_u64) == Some(id) {
                return value
                    .get("result")
                    .cloned()
                    .ok_or_else(|| "The packaged MCP rejected the request.".into());
            }
        }
    };
    send(json!({
        "jsonrpc":"2.0", "id":1, "method":"initialize",
        "params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"LotusPulse setup","version":"1"}}
    }))?;
    wait(1)?;
    send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))?;
    // The tray can announce its instance before it has published its first sample.
    for id in 2..=4 {
        send(
            json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{"name":"lotus_status","arguments":{}}}),
        )?;
        let result = wait(id)?;
        if result.get("isError").and_then(Value::as_bool) != Some(true)
            && result
                .pointer("/structuredContent/reading")
                .is_some_and(Value::is_object)
        {
            drop(input);
            return process.wait(Duration::from_secs(2));
        }
        if id < 4 {
            thread::sleep(Duration::from_millis(750));
        }
    }
    Err("lotus_status did not return a reading. Check that LotusPulse is sampling.".into())
}
