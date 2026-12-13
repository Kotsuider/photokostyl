use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Mutex, MutexGuard, mpsc};
use std::time::Duration;

use photocraft_geom::Rect;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{EngineError, Result, jobs::JobCtx};

const MAX_RGB_BYTES: usize = 32 * 1024 * 1024 * 3;
static WORKER: Mutex<Option<Worker>> = Mutex::new(None);

fn error(message: impl Into<String>) -> EngineError {
    EngineError::Other(message.into())
}

pub(super) fn home() -> Result<PathBuf> {
    if !cfg!(windows) {
        return Err(error("The configured LaMa runtime requires Windows."));
    }
    let exe = std::env::current_exe().map_err(|e| error(e.to_string()))?;
    let parent = exe.parent().ok_or_else(|| error("Cannot locate the LaMa runtime folder."))?;
    let configured = || std::fs::read_to_string(parent.join("lama-runtime-path.txt")).ok().map(|path| PathBuf::from(path.trim()));
    let folder = std::env::var_os("PHOTOCRAFT_LAMA_HOME").map(PathBuf::from).or_else(configured).unwrap_or_else(|| parent.join("LaMa"));
    if !folder.is_absolute() || !folder.join("runtime/python.exe").is_file() || !folder.join("model/weights/lama_large_512px.ckpt").is_file() {
        return Err(error(
            "LaMa needs an absolute runtime folder with runtime/python.exe and model weights. Set PHOTOCRAFT_LAMA_HOME or lama-runtime-path.txt.",
        ));
    }
    Ok(folder)
}

#[derive(Deserialize)]
struct Header {
    device: Option<String>,
    error: Option<String>,
    pixels: usize,
}

struct Reply {
    header: Header,
    rgb: Vec<u8>,
}

struct Worker {
    child: Child,
    input: ChildStdin,
    output: mpsc::Receiver<io::Result<Reply>>,
}

impl Worker {
    fn start() -> Result<Self> {
        let root = home()?;
        let mut command = Command::new(root.join("runtime/python.exe"));
        command.arg("-u").arg("-c").arg(include_str!("worker.py")).arg(&root).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let mut child = command.spawn().map_err(|e| error(format!("Cannot start LaMa: {e}")))?;
        let input = child.stdin.take().ok_or_else(|| error("Cannot open LaMa's input pipe."))?;
        let mut stdout = child.stdout.take().ok_or_else(|| error("Cannot open LaMa's output pipe."))?;
        let (tx, output) = mpsc::sync_channel(1);
        let worker = Self { child, input, output };
        std::thread::Builder::new()
            .name("photocraft-lama-output".into())
            .spawn(move || {
                loop {
                    let reply = read_reply(&mut stdout);
                    let closed = reply.is_err();
                    if tx.send(reply).is_err() || closed {
                        break;
                    }
                }
            })
            .map_err(|e| error(format!("Cannot start LaMa's output reader: {e}")))?;
        Ok(worker)
    }

    fn request(&mut self, request: &Value, rgb: &[u8], mask: &[u8], ctx: &JobCtx) -> Result<Reply> {
        ctx.check()?;
        let write_error = |e| error(format!("LaMa input failed: {e}"));
        self.input.write_all(request.to_string().as_bytes()).map_err(write_error)?;
        self.input.write_all(b"\n").map_err(write_error)?;
        self.input.write_all(rgb).map_err(write_error)?;
        self.input.write_all(mask).map_err(write_error)?;
        self.input.flush().map_err(write_error)?;
        loop {
            ctx.check()?;
            match self.output.recv_timeout(Duration::from_millis(100)) {
                Ok(reply) => return reply.map_err(|e| error(format!("LaMa output failed: {e}"))),
                Err(mpsc::RecvTimeoutError::Timeout) => (),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(error("LaMa stopped without returning a result.")),
            }
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_reply(output: &mut impl Read) -> io::Result<Reply> {
    let mut size = [0; 4];
    output.read_exact(&mut size)?;
    let size = u32::from_le_bytes(size) as usize;
    if size > 16 * 1024 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid LaMa reply header"));
    }
    let mut encoded = vec![0; size];
    output.read_exact(&mut encoded)?;
    let header: Header = serde_json::from_slice(&encoded)?;
    if header.pixels > MAX_RGB_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid LaMa reply size"));
    }
    let mut rgb = vec![0; header.pixels];
    output.read_exact(&mut rgb)?;
    Ok(Reply { header, rgb })
}

fn lock() -> Result<MutexGuard<'static, Option<Worker>>> {
    WORKER.try_lock().map_err(|_| error("A LaMa operation is already running."))
}

fn request(value: &Value, rgb: &[u8], mask: &[u8], ctx: &JobCtx) -> Result<Reply> {
    let mut state = lock()?;
    if state.is_none() {
        *state = Some(Worker::start()?);
    }
    let worker = state.as_mut().ok_or_else(|| error("LaMa did not start."))?;
    match worker.request(value, rgb, mask, ctx) {
        Ok(reply) => match &reply.header.error {
            Some(message) => Err(error(format!("LaMa: {message}"))),
            None => Ok(reply),
        },
        Err(e) => {
            *state = None;
            Err(e)
        }
    }
}

pub(super) fn load(ctx: &JobCtx) -> Result<String> {
    ctx.progress(0.1, "Loading LaMa model");
    request(&json!({"op": "load"}), &[], &[], ctx)?.header.device.ok_or_else(|| error("LaMa did not report its device."))
}

pub(super) fn infer(area: Rect, rgb: &[u8], mask: &[u8], ctx: &JobCtx) -> Result<Vec<u8>> {
    let reply = request(&json!({"op": "infer", "width": area.width(), "height": area.height()}), rgb, mask, ctx)?;
    if reply.rgb.len() != rgb.len() {
        return Err(error("LaMa returned an image of the wrong size."));
    }
    Ok(reply.rgb)
}

pub(super) fn unload() -> Result<bool> {
    Ok(lock()?.take().is_some())
}
